//! What a phone writes on its direct socket by itself: pongs, and whether something runs on it.

use super::outer::{NodeKeepalive, OuterLink, dial_direct_ws, start_outer_link};
use super::{PenClientError, relay_connector};
use crate::liveness::{Liveness, LivenessMode, REQUEST_WORK_MAX, WORK_HOLD};
use crate::pen::wire::{DIRECT_KEEPALIVE_ADAPTIVE, DIRECT_KEEPALIVE_HEADER, close_code};
use futures_util::{SinkExt, StreamExt};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::DuplexStream;
use tokio::time::Instant;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::Role;

struct Pair {
    link: OuterLink,
    node: WebSocketStream<DuplexStream>,
    liveness: Liveness,
}

async fn pair(keepalive: NodeKeepalive) -> Pair {
    let liveness = Liveness::new(Arc::new(crate::svc::SystemSvcClock::new()));
    liveness.set_mode(LivenessMode::Foreground);
    let (near, far) = tokio::io::duplex(1 << 20);
    let ws = WebSocketStream::from_raw_socket(near, Role::Client, None).await;
    let node = WebSocketStream::from_raw_socket(far, Role::Server, None).await;
    let link = start_outer_link(
        ws,
        true,
        keepalive,
        Duration::from_secs(10),
        &liveness,
        Instant::now(),
    );
    Pair {
        link,
        node,
        liveness,
    }
}

impl Pair {
    fn work(&self) -> &crate::liveness::LinkWork {
        self.link.stats.as_ref().expect("stats").work()
    }

    /// The texts the phone writes in the next `time`. The node answers its keepalive.
    async fn says(&mut self, time: Duration) -> Vec<String> {
        let end = Instant::now() + time;
        let mut said = Vec::new();
        while let Ok(Some(Ok(m))) = tokio::time::timeout_at(end, self.node.next()).await {
            match m {
                Message::Text(t) if t == "ping" => {
                    self.node.send(Message::text("pong")).await.expect("pong");
                }
                Message::Text(t) => said.push(t.to_string()),
                _ => {}
            }
        }
        said
    }

    /// Everything the phone writes in the next `time`.
    async fn hears(&mut self, time: Duration) -> Vec<Message> {
        let end = Instant::now() + time;
        let mut heard = Vec::new();
        while let Ok(Some(Ok(m))) = tokio::time::timeout_at(end, self.node.next()).await {
            heard.push(m);
        }
        heard
    }
}

#[tokio::test(start_paused = true)]
async fn a_ping_of_the_node_gets_exactly_one_pong() {
    let mut p = pair(NodeKeepalive::FollowsWork).await;
    p.hears(Duration::from_secs(1)).await;
    for n in 0..5 {
        let payload = format!("pen-{n}");
        p.node
            .send(Message::Ping(payload.clone().into()))
            .await
            .expect("ping");
        let pongs: Vec<_> = p
            .hears(Duration::from_secs(1))
            .await
            .into_iter()
            .filter(|m| matches!(m, Message::Pong(_)))
            .collect();
        assert_eq!(pongs, [Message::Pong(payload.into())]);
    }
    let _ = (&p.link, &p.liveness);
}

/// The pong does not wait for anything the phone writes, and nothing it writes waits for a pong.
#[tokio::test(start_paused = true)]
async fn a_pong_goes_out_beside_data_in_both_directions() {
    let mut p = pair(NodeKeepalive::FollowsWork).await;
    p.hears(Duration::from_secs(1)).await;
    p.node
        .send(Message::binary(vec![1; 9]))
        .await
        .expect("data");
    p.node.send(Message::Ping("a".into())).await.expect("ping");
    p.node
        .send(Message::binary(vec![2; 9]))
        .await
        .expect("data");
    p.link.send_binary(vec![3; 9]).await.expect("send");
    let heard = p.hears(Duration::from_secs(1)).await;
    assert_eq!(
        heard
            .iter()
            .filter(|m| **m == Message::Pong("a".into()))
            .count(),
        1,
        "{heard:?}"
    );
    assert!(heard.contains(&Message::binary(vec![3; 9])), "{heard:?}");
    assert_eq!(p.link.recv_binary().await.expect("first"), vec![1; 9]);
    assert_eq!(p.link.recv_binary().await.expect("second"), vec![2; 9]);
}

const SECOND: Duration = Duration::from_secs(1);

#[tokio::test(start_paused = true)]
async fn the_node_hears_when_work_begins_and_ends() {
    let mut p = pair(NodeKeepalive::FollowsWork).await;
    assert!(
        p.says(60 * SECOND).await.is_empty(),
        "nobody reports: it stays active"
    );
    p.work().follow();
    assert_eq!(p.says(WORK_HOLD + SECOND).await, ["idle"]);

    p.work().request_sent("r1");
    assert_eq!(
        p.says(30 * SECOND).await,
        ["active"],
        "a slow answer is work"
    );
    p.work().request_answered("r1");
    assert_eq!(p.says(WORK_HOLD + SECOND).await, ["idle"]);

    p.work().set_turn(true);
    assert_eq!(
        p.says(600 * SECOND).await,
        ["active"],
        "a silent turn is work"
    );
    p.work().set_turn(false);
    assert!(p.says(WORK_HOLD - SECOND).await.is_empty());
    assert_eq!(p.says(2 * SECOND).await, ["idle"]);

    p.work().request_sent("never answered");
    assert_eq!(p.says(REQUEST_WORK_MAX - SECOND).await, ["active"]);
    assert_eq!(p.says(2 * SECOND).await, ["idle"]);

    p.work().request_sent("slow");
    p.work().request_waits("slow", 5 * REQUEST_WORK_MAX);
    assert_eq!(p.says(5 * REQUEST_WORK_MAX - SECOND).await, ["active"]);
    assert_eq!(p.says(2 * SECOND).await, ["idle"]);
}

#[tokio::test(start_paused = true)]
async fn a_row_of_requests_is_one_piece_of_work() {
    let mut p = pair(NodeKeepalive::FollowsWork).await;
    p.work().follow();
    p.says(WORK_HOLD + SECOND).await;
    let mut heard = Vec::new();
    for n in 0..10 {
        p.work().request_sent(&n.to_string());
        heard.extend(p.says(SECOND).await);
        p.work().request_answered(&n.to_string());
        heard.extend(p.says(2 * SECOND).await);
    }
    assert_eq!(heard, ["active"]);
}

/// A text it does not know closes the socket of an older node.
#[tokio::test(start_paused = true)]
async fn an_older_node_hears_nothing_about_work() {
    let mut p = pair(NodeKeepalive::EverySecond).await;
    p.work().follow();
    assert!(p.says(WORK_HOLD + SECOND).await.is_empty());
    p.work().request_sent("r1");
    assert!(p.says(SECOND).await.is_empty());
}

/// How long until a phone that sends something knows that its link is dead. Both kinds of node.
#[tokio::test(start_paused = true)]
async fn sending_on_a_dead_link_at_rest_ends_it_after_the_short_wait() {
    for keepalive in [NodeKeepalive::FollowsWork, NodeKeepalive::EverySecond] {
        let mut p = pair(keepalive).await;
        p.work().follow();
        // The node answers until the phone rests. Then it is gone.
        for _ in 0..8 {
            if p.hears(SECOND).await.contains(&Message::text("ping")) {
                p.node.send(Message::text("pong")).await.expect("pong");
            }
        }
        let sent = Instant::now();
        p.work().request_sent("r1");
        let end = p.link.recv_binary().await.expect_err("dead");
        assert_eq!(end.close_code(), Some(close_code::TIMEOUT));
        let took = sent.elapsed();
        assert!(
            took <= Duration::from_millis(3_600),
            "{keepalive:?}: {took:?}"
        );
    }
}

/// The person answers a notification while the app is in the background.
#[tokio::test(start_paused = true)]
async fn sending_on_a_dead_link_in_the_background_ends_it_soon_too() {
    let mut p = pair(NodeKeepalive::FollowsWork).await;
    p.work().follow();
    p.liveness.set_mode(LivenessMode::Quiet);
    p.says(WORK_HOLD + 3 * SECOND).await;
    let sent = Instant::now();
    p.work().request_sent("r1");
    let end = p.link.recv_binary().await.expect_err("dead");
    assert_eq!(end.close_code(), Some(close_code::TIMEOUT));
    let took = sent.elapsed();
    assert!(took <= Duration::from_millis(3_600), "{took:?}");
}

/// The network goes away while a turn runs, and then the person sends something.
#[tokio::test(start_paused = true)]
async fn sending_into_a_silence_during_a_turn_ends_a_dead_link_too() {
    let mut p = pair(NodeKeepalive::FollowsWork).await;
    p.work().follow();
    p.work().set_turn(true);
    for _ in 0..12 {
        p.node.send(Message::Ping("x".into())).await.expect("ping");
        p.says(SECOND).await;
    }
    let gone = Instant::now();
    p.hears(3 * SECOND).await;
    p.work().request_sent("r1");
    let end = p.link.recv_binary().await.expect_err("dead");
    assert_eq!(end.close_code(), Some(close_code::TIMEOUT));
    let took = gone.elapsed();
    // One older ping may have waited, so the first answer would not count: 3.5 s from the send.
    assert!(took <= Duration::from_millis(6_600), "{took:?}");
}

/// An active link that hears its node is not asked again for every message.
#[tokio::test(start_paused = true)]
async fn sending_on_a_lively_link_asks_nothing_extra() {
    let mut p = pair(NodeKeepalive::FollowsWork).await;
    p.work().follow();
    p.work().set_turn(true);
    let mut asked = 0;
    for n in 0..60 {
        p.node.send(Message::Ping("x".into())).await.expect("ping");
        p.work().request_sent(&n.to_string());
        for m in p.hears(SECOND).await {
            if m == Message::text("ping") {
                asked += 1;
                p.node.send(Message::text("pong")).await.expect("pong");
            }
        }
    }
    assert!(asked <= 8, "its own ping every 10 s: {asked}");
}

/// The header of a dial, and what the phone makes of an answer without it.
#[tokio::test]
async fn a_direct_dial_asks_for_adaptive_pings_and_believes_only_a_node_that_has_them() {
    use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
    for has_them in [true, false] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let url = format!("ws://{}/v1/client/n", listener.local_addr().expect("addr"));
        let node = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.expect("accept");
            let mut asked = false;
            // discipline-allow: suppression-reason tungstenite sets the error type of this callback
            #[allow(clippy::result_large_err)]
            let ws =
                tokio_tungstenite::accept_hdr_async(tcp, |req: &Request, mut res: Response| {
                    asked = req
                        .headers()
                        .get(DIRECT_KEEPALIVE_HEADER)
                        .is_some_and(|v| v == DIRECT_KEEPALIVE_ADAPTIVE);
                    if has_them {
                        let value = DIRECT_KEEPALIVE_ADAPTIVE.parse().expect("value");
                        res.headers_mut().insert(DIRECT_KEEPALIVE_HEADER, value);
                    }
                    Ok(res)
                })
                .await
                .expect("upgrade");
            (ws, asked)
        });
        let link: Result<OuterLink, PenClientError> = dial_direct_ws(
            &url,
            relay_connector().expect("tls"),
            std::future::pending(),
        )
        .await;
        let link = link.expect("dial");
        let (mut ws, asked) = node.await.expect("node");
        assert!(asked);
        // Reported from the start and nothing runs: the phone says so after the hold, and only to such a node.
        link.stats.as_ref().expect("stats").work().follow();
        let first = tokio::time::timeout(WORK_HOLD + 2 * SECOND, ws.next()).await;
        match first {
            Ok(m) => assert_eq!(
                (has_them, m.expect("open").expect("ok")),
                (true, Message::text("idle"))
            ),
            Err(_) => assert!(!has_them, "it heard nothing"),
        }
    }
}
