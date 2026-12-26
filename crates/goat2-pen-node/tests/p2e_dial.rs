//! P2-E: `service.dial`, `service.dial.direct` and `service.dial.primary` through `Daemon::install(&ServicesLane)`
//! with a fake [`SessionOpener`] standing in for lane P2-D: ops and features only with an opener, the verified-only
//! gate, the `ready` answer with the Rust marker, early bytes, frames up to 1 MiB and the FIN rules, the 512-slot
//! dial pool (lowered) that frees the control slot, the revoke sweep through `Core::admit`, refusals, failed opens,
//! the direct and primary pre-checks, and a hang-up that cancels the dial.
#![cfg(unix)]

#[path = "p2e_support.rs"]
mod support;

use std::sync::Arc;

use goat2_pen_net::conn::BoxConn;
use goat2_pen_node::services::{
    OpenFailure, OpenFuture, OpenRequest, Opened, ServiceLimits, ServicesConfig, ServicesLane,
    SessionOpener, Target,
};
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::wire::close_code;
use serde_json::json;
use support::*;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::{mpsc, oneshot};

type Pending = (OpenRequest, oneshot::Sender<Result<Opened, OpenFailure>>);

/// Hands every open to the test, which answers it.
struct FakeOpener(mpsc::UnboundedSender<Pending>);

impl SessionOpener for FakeOpener {
    fn open(&self, request: OpenRequest) -> OpenFuture {
        let (tx, rx) = oneshot::channel();
        let _ = self.0.send((request, tx));
        Box::pin(async move {
            rx.await.unwrap_or(Err(OpenFailure {
                code: 0,
                error: "test opener gone".into(),
            }))
        })
    }
}

struct Node {
    s: Scratch,
    peer: PenIdentity,
    d: Running,
    opens: mpsc::UnboundedReceiver<Pending>,
}

async fn node(
    relays: &[&str],
    addrs: Option<Vec<String>>,
    limits: impl FnOnce(&mut goat2_pen_node::runtime::ControlLimits),
) -> Node {
    let s = scratch(relays);
    let peer = s.add_peer(21, "node-b", addrs);
    let (tx, opens) = mpsc::unbounded_channel();
    let lane = ServicesLane::new(ServicesConfig {
        opener: Some(Arc::new(FakeOpener(tx))),
        limits: ServiceLimits {
            direct_loopback: false,
            ..ServiceLimits::default()
        },
        ..ServicesConfig::default()
    });
    let d = start(s.options(limits), &[&lane, &NoLinks]).await;
    Node { s, peer, d, opens }
}

impl Node {
    fn dial_line(&self, op: &str, extra: &str) -> Vec<u8> {
        format!(
            "{{\"op\":\"{op}\",\"name\":\"echo\",\"nodeId\":\"{}\",\"noisePub\":\"{}\"{extra}}}\n",
            self.peer.node_id(),
            self.peer.noise_pub_b64()
        )
        .into_bytes()
    }

    /// The next open; answered with a session on `used`, whose member end is returned.
    async fn accept(&mut self, used: &str) -> (OpenRequest, BoxConn) {
        let (req, answer) = tokio::time::timeout(WAIT, self.opens.recv())
            .await
            .unwrap()
            .unwrap();
        let (link, remote) = link_pair();
        // a direct win names the candidate that won
        let winner = if used == "direct" {
            req.direct[0].clone()
        } else {
            used.to_owned()
        };
        let _ = answer.send(Ok(Opened {
            link,
            used: used.into(),
            winner,
        }));
        (req, remote)
    }

    /// A verified dial that became a stream; the program's connection and the member's end.
    async fn stream(
        &mut self,
        early: &[u8],
    ) -> (
        Client,
        tokio::io::DuplexStream,
        tokio::task::JoinHandle<Result<(), goat2_pen_net::splice::SpliceError>>,
    ) {
        let mut c = Client::verified(&self.s).await;
        let mut line = self.dial_line("service.dial", "");
        line.extend_from_slice(early);
        c.send(&line).await;
        let (_, remote) = self.accept("wss://relay.example").await;
        assert_eq!(c.json().await["t"], "ready");
        let (member, task) = member_side(remote);
        (c, member, task)
    }
}

fn frame(b: &[u8]) -> Vec<u8> {
    let mut f = u32::try_from(b.len()).unwrap().to_be_bytes().to_vec();
    f.extend_from_slice(b);
    f
}

#[tokio::test]
async fn dial_ops_and_features_need_an_opener() {
    let s = scratch(&[]);
    let lane = ServicesLane::default();
    let _d = start(s.options(|_| {}), &[&lane]).await;
    let mut c = Client::connect(&s).await;
    c.send(CHECK).await;
    assert_eq!(c.json().await["features"], json!([]));
    c.send(b"{\"op\":\"service.dial\"}\n").await;
    assert_eq!(
        c.json().await,
        json!({"error": "unknown op \"service.dial\""})
    );
    let n = node(&[], None, |_| {}).await;
    let mut c = Client::connect(&n.s).await;
    c.send(CHECK).await;
    assert_eq!(
        c.json().await["features"],
        json!([
            "service.dial/1",
            "service.dial.direct/1",
            "service.dial.primary/1"
        ])
    );
}

#[tokio::test]
async fn a_dial_without_the_check_reaches_the_opener() {
    let mut n = node(&["wss://relay.example"], None, |_| {}).await;
    let mut c = Client::connect(&n.s).await;
    c.send(&n.dial_line("service.dial", "")).await;
    let (req, _remote) = n.accept("wss://relay.example").await;
    assert_eq!(req.target, Target::Service("echo".into()));
    let ready: serde_json::Value = serde_json::from_slice(&c.line().await).unwrap();
    assert_eq!(
        (&ready["t"], &ready["impl"]),
        (&json!("ready"), &json!("rust"))
    );
}

#[tokio::test]
async fn a_ready_stream_carries_frames_both_ways() {
    let mut n = node(&["wss://relay.example"], None, |_| {}).await;
    let mut c = Client::verified(&n.s).await;
    let mut line = n.dial_line("service.dial", "");
    line.extend(frame(b"hi"));
    c.send(&line).await;
    let (req, remote) = n.accept("wss://relay.example").await;
    assert_eq!(req.target, Target::Service("echo".into()));
    assert_eq!(
        (req.relays.clone(), req.direct.clone()),
        (vec!["wss://relay.example".to_owned()], vec![])
    );
    let ready = String::from_utf8(c.line().await).unwrap();
    assert_eq!(
        ready,
        format!(
            "{{\"impl\":\"rust\",\"nodeId\":\"{}\",\"noisePub\":\"{}\",\"path\":\"pen-path v1 relay wss://relay.example\",\"t\":\"ready\"}}\n",
            n.peer.node_id(),
            n.peer.noise_pub_b64()
        )
    );
    let (mut member, task) = member_side(remote);
    let mut b = [0u8; 2];
    member.read_exact(&mut b).await.unwrap();
    assert_eq!(&b, b"hi", "bytes sent with the request reach the member");
    member.write_all(b"back").await.unwrap();
    assert_eq!(c.bytes(4).await, b"back", "the member's bytes come raw");
    // a frame of exactly 1 MiB passes
    let big = vec![9u8; 1 << 20];
    c.send(&frame(&big)).await;
    let mut got = vec![0u8; 1 << 20];
    tokio::time::timeout(WAIT, member.read_exact(&mut got))
        .await
        .unwrap()
        .unwrap();
    assert!(got == big);
    c.send(&frame(b"")).await;
    assert!(
        read_all(&mut member).await.is_empty(),
        "the zero frame is the program's FIN"
    );
    member.shutdown().await.unwrap();
    assert!(c.eof().await, "the member's FIN half-closes the socket");
    assert_eq!(close_code(task).await, 0);
}

#[tokio::test]
async fn an_oversized_frame_aborts_the_stream() {
    let mut n = node(&["wss://relay.example"], None, |_| {}).await;
    let (mut c, _member, task) = n.stream(b"").await;
    c.send(&u32::try_from((1 << 20) + 1).unwrap().to_be_bytes())
        .await;
    assert_eq!(close_code(task).await, close_code::OFFLINE);
    assert!(c.eof().await);
}

#[tokio::test]
async fn a_byte_after_the_fin_aborts_the_stream() {
    let mut n = node(&["wss://relay.example"], None, |_| {}).await;
    let (mut c, _member, task) = n.stream(b"").await;
    c.send(&frame(b"")).await;
    c.send(b"x").await;
    assert_eq!(close_code(task).await, close_code::OFFLINE);
}

#[tokio::test]
async fn dials_use_their_own_pool_and_free_the_control_slot() {
    let mut n = node(&["wss://relay.example"], None, |l| {
        l.conn_cap = 1;
        l.dial_cap = 1;
    })
    .await;
    let (_c, _member, _task) = n.stream(b"").await;
    let mut b = Client::verified(&n.s).await;
    b.send(&n.dial_line("service.dial", "")).await;
    assert_eq!(
        b.json().await,
        json!({"t": "busy", "error": "too many service streams"})
    );
    drop(b);
    let mut st = Client::connect(&n.s).await;
    st.send(b"{\"op\":\"status\"}\n").await;
    assert!(
        st.line().await.starts_with(b"{\"impl\""),
        "the live stream holds no control slot"
    );
}

#[tokio::test]
async fn a_revoke_closes_the_live_stream() {
    let mut n = node(&["wss://relay.example"], None, |_| {}).await;
    let mut streams = Vec::new();
    for _ in 0..40 {
        streams.push(n.stream(b"").await);
    }
    n.s.revoke(&n.d.core, &n.peer);
    // what the member sends once the revoke returned never reaches the program
    // (the first member sends nothing, so its splice reads the close code itself rather than a send error)
    for (_, member, _) in streams.iter_mut().skip(1) {
        let _ = member.write_all(b"late").await;
    }
    for (i, (mut c, _member, task)) in streams.into_iter().enumerate() {
        let code = close_code(task).await;
        if i == 0 {
            assert_eq!(
                code,
                close_code::NOT_ADMITTED,
                "Go closes a revoked session 4401"
            );
        }
        assert!(read_all(&mut c.r).await.is_empty());
    }
    // and the revoked member is refused from then on, before any open
    let mut c = Client::verified(&n.s).await;
    c.send(&n.dial_line("service.dial", "")).await;
    assert_eq!(c.json().await["t"], "refused");
    assert!(n.opens.try_recv().is_err());
}

#[tokio::test]
async fn refusals_and_failures_use_go_texts() {
    let mut n = node(&["wss://relay.example"], None, |_| {}).await;
    let other = "b".repeat(26);
    for (line, want) in [
        (
            format!(
                "{{\"op\":\"service.dial\",\"name\":\"echo\",\"nodeId\":\"{other}\",\"noisePub\":\"{}\"}}\n",
                n.peer.noise_pub_b64()
            ),
            json!({"t": "refused", "error": format!("node {other} is not a member")}),
        ),
        (
            format!(
                "{{\"op\":\"service.dial\",\"name\":\"echo\",\"nodeId\":\"{}\",\"noisePub\":\"{KEY}\"}}\n",
                n.peer.node_id()
            ),
            json!({"t": "refused", "error": format!("node {} has a different Noise key in this machine's view than noisePub", n.peer.node_id())}),
        ),
        (
            "{\"op\":\"service.dial\",\"name\":\"echo\",\"nodeId\":\"x\",\"noisePub\":\"y\"}\n"
                .to_owned(),
            json!({"error": "bad nodeId"}),
        ),
        (
            "{\"op\":\"service.dial\",\"name\":\"Echo\"}\n".to_owned(),
            json!({"error": "a service name is 1 to 32 of a-z 0-9 -, starts with a letter, and is not pen"}),
        ),
    ] {
        let mut c = Client::verified(&n.s).await;
        c.send(line.as_bytes()).await;
        assert_eq!(c.json().await, want);
    }
    let mut c = Client::verified(&n.s).await;
    c.send(&n.dial_line("service.dial", "")).await;
    let (_, answer) = tokio::time::timeout(WAIT, n.opens.recv())
        .await
        .unwrap()
        .unwrap();
    let _ = answer.send(Err(OpenFailure {
        code: close_code::OFFLINE,
        error: "closed 4404".into(),
    }));
    assert_eq!(
        c.json().await,
        json!({"t": "failed", "error": "node-b is offline"})
    );
}

#[tokio::test]
async fn direct_dials_need_a_published_address() {
    let mut n = node(&["wss://relay.example"], None, |_| {}).await;
    let mut c = Client::verified(&n.s).await;
    c.send(&n.dial_line("service.dial.direct", "")).await;
    assert_eq!(
        c.json().await,
        json!({"t": "failed", "code": "no_direct_path", "error": format!("node {} publishes no direct address", n.peer.node_id())})
    );
    assert!(n.opens.try_recv().is_err(), "nothing was dialed");
    let mut n = node(
        &["wss://relay.example"],
        Some(vec!["192.168.1.9:4000".into()]),
        |_| {},
    )
    .await;
    let m =
        n.d.core
            .view()
            .member_by_node_id(&n.peer.node_id())
            .cloned()
            .unwrap();
    assert_eq!(m.addrs, Some(vec!["192.168.1.9:4000".to_owned()]), "{m:?}");
    let mut c = Client::verified(&n.s).await;
    c.send(&n.dial_line("service.dial.direct", "")).await;
    let (req, _remote) = n.accept("direct").await;
    assert_eq!(req.direct, vec!["ws://192.168.1.9:4000".to_owned()]);
    assert!(req.relays.is_empty() && req.fallback.is_empty());
    let j = c.json().await;
    assert_eq!(j["path"], "pen-path v1 direct lan");
}

#[tokio::test]
async fn primary_dials_move_only_onto_the_first_relay() {
    let mut n = node(
        &["wss://a.example", "wss://b.example"],
        Some(vec!["192.168.1.9:4000".into()]),
        |_| {},
    )
    .await;
    for relay in ["", "wss://a.example:443/"] {
        let mut c = Client::verified(&n.s).await;
        c.send(&n.dial_line("service.dial.primary", &format!(",\"relay\":\"{relay}\"")))
            .await;
        assert_eq!(
            c.json().await,
            json!({"t": "failed", "code": "no_better_path", "error": "the session already runs on this node's primary relay"})
        );
    }
    let mut c = Client::verified(&n.s).await;
    c.send(&n.dial_line("service.dial.primary", ",\"relay\":\"wss://b.example\""))
        .await;
    let (req, _remote) = n.accept("wss://a.example").await;
    assert_eq!(req.relays, vec!["wss://a.example".to_owned()]);
    assert!(req.direct.is_empty());
    assert_eq!(c.json().await["t"], "ready");
    let mut none = node(&[], None, |_| {}).await;
    let mut c = Client::verified(&none.s).await;
    c.send(&none.dial_line("service.dial.primary", ",\"relay\":\"wss://b.example\""))
        .await;
    assert_eq!(c.json().await["code"], "no_better_path");
    assert!(none.opens.try_recv().is_err());
}

#[tokio::test]
async fn a_hang_up_during_the_dial_cancels_it() {
    let mut n = node(&["wss://relay.example"], None, |_| {}).await;
    let mut c = Client::verified(&n.s).await;
    c.send(&n.dial_line("service.dial", "")).await;
    let (_, mut answer) = tokio::time::timeout(WAIT, n.opens.recv())
        .await
        .unwrap()
        .unwrap();
    c.w.shutdown().await.unwrap();
    tokio::time::timeout(WAIT, answer.closed()).await.unwrap();
    assert!(c.eof().await, "nothing answers a program that left");
}

#[tokio::test]
async fn the_fail_closed_state_cancels_a_dial_in_progress() {
    let s = scratch(&["wss://relay.example"]);
    let peer = s.add_peer(21, "node-b", None);
    let (tx, mut opens) = mpsc::unbounded_channel();
    let lane = ServicesLane::new(ServicesConfig {
        opener: Some(Arc::new(FakeOpener(tx))),
        ..ServicesConfig::default()
    });
    let mut o = s.options(|_| {});
    o.signout_every = std::time::Duration::from_millis(20);
    let d = start(o, &[&lane, &NoLinks]).await;
    let mut c = Client::verified(&s).await;
    c.send(
        format!(
            "{{\"op\":\"service.dial\",\"name\":\"echo\",\"nodeId\":\"{}\",\"noisePub\":\"{}\"}}\n",
            peer.node_id(),
            peer.noise_pub_b64()
        )
        .as_bytes(),
    )
    .await;
    let (_, mut answer) = tokio::time::timeout(WAIT, opens.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(d.core.dial_slots().available_permits(), 511);
    std::fs::write(s.home.path("signout.pending"), b"1\n").unwrap();
    tokio::time::timeout(WAIT, answer.closed()).await.unwrap();
    let j = c.json().await;
    assert_eq!(j["t"], "refused");
    assert!(
        j["error"]
            .as_str()
            .unwrap()
            .starts_with("this node failed closed: "),
        "{j}"
    );
    until(|| d.core.dial_slots().available_permits() == 512).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_revoke_inside_a_running_splice_poll_delivers_nothing() {
    let mut n = node(&["wss://relay.example"], None, |_| {}).await;
    let mut c = Client::verified(&n.s).await;
    c.send(&n.dial_line("service.dial", "")).await;
    let (_req, answer) = tokio::time::timeout(WAIT, n.opens.recv())
        .await
        .unwrap()
        .unwrap();
    let (ours, remote) = goat2_pen_net::conn::pipe();
    let (link, pause) = PausingLink::new(ours);
    let _ = answer.send(Ok(Opened {
        link: Arc::clone(&link) as Arc<dyn goat2_pen_net::conn::Link>,
        used: "wss://relay.example".into(),
        winner: "wss://relay.example".into(),
    }));
    assert_eq!(c.json().await["t"], "ready");
    link.wake.notify_one();
    let release = paused(pause).await;
    // the splice's poll is running and stopped before its read; the revoke returns meanwhile
    n.s.revoke(&n.d.core, &n.peer);
    remote
        .send(&[goat2_pen_net::splice::TYPE_DATA, 42])
        .await
        .unwrap();
    release.send(()).unwrap();
    assert!(
        read_all(&mut c.r).await.is_empty(),
        "no byte the member sent after the revoke reaches the program"
    );
    let code = tokio::time::timeout(WAIT, async {
        loop {
            if let Err(e) = remote.recv().await {
                break e.code();
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(code, close_code::NOT_ADMITTED);
}

#[tokio::test]
async fn only_mode_any_enables_offline_memory() {
    struct RecordingOpener(mpsc::UnboundedSender<(bool, Pending)>);

    impl SessionOpener for RecordingOpener {
        fn open(&self, request: OpenRequest) -> OpenFuture {
            self.open_with_offline(request, false)
        }

        fn open_with_offline(&self, request: OpenRequest, use_offline_memory: bool) -> OpenFuture {
            let (tx, rx) = oneshot::channel();
            let _ = self.0.send((use_offline_memory, (request, tx)));
            Box::pin(async move {
                rx.await.unwrap_or(Err(OpenFailure {
                    code: 0,
                    error: "test opener gone".into(),
                }))
            })
        }
    }

    let s = scratch(&["wss://a.example", "wss://b.example"]);
    let peer = s.add_peer(21, "node-b", Some(vec!["198.51.100.7:4433".into()]));
    let (tx, mut opens) = mpsc::unbounded_channel();
    let lane = ServicesLane::new(ServicesConfig {
        opener: Some(Arc::new(RecordingOpener(tx))),
        limits: ServiceLimits {
            direct_loopback: false,
            ..ServiceLimits::default()
        },
        ..ServicesConfig::default()
    });
    let _d = start(s.options(|_| {}), &[&lane, &NoLinks]).await;

    for (op, extra, expected_offline) in [
        ("service.dial", "", true),
        (
            "service.dial.primary",
            ",\"relay\":\"wss://b.example\"",
            false,
        ),
        ("service.dial.direct", "", false),
    ] {
        let mut c = Client::verified(&s).await;
        c.send(
            format!(
                "{{\"op\":\"{op}\",\"name\":\"echo\",\"nodeId\":\"{}\",\"noisePub\":\"{}\"{extra}}}\n",
                peer.node_id(),
                peer.noise_pub_b64()
            )
            .as_bytes(),
        )
        .await;
        let (use_offline, (_req, answer)) = tokio::time::timeout(WAIT, opens.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            use_offline, expected_offline,
            "{op} offline memory flag mismatch"
        );
        let _ = answer.send(Err(OpenFailure {
            code: close_code::OFFLINE,
            error: "peer offline".into(),
        }));
        let _ = c.json().await;
    }
}
