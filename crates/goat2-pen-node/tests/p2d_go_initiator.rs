//! T4 for lane P2-D: Go's own initiator (P1-A's `pen/conformance-vectors/host/cmd/initiator`, which runs
//! `session.InitiateHandshake` and `Confirm` from `pen/internal/session`) against a Rust daemon that installed
//! `SessionsLane` (`Daemon::install`), with every link handed to the lane's accept queue as an uplink would.
//!
//! Covered: a member's session established and served through a desk, metered under Go's own handshake hash; the PQ
//! policies of both ends (prefer, require, off: hybrid, classical, 4400 refusals both ways); a join with the desk's PSK
//! and with a wrong one; the refusals (explained `unregistered` with no service registration, explained `unlisted`
//! from a client desk, plain 4401 for a non-member and for a join nobody serves, 4404 for a member stream nobody
//! serves); a member's non-canonical payload (a case-variant member Go reads last, a malformed `assertion`) closed
//! 4400 before admission, as Go does; and a live session cut 4401 synchronously by a committed revoke, 4404 when the
//! node fails closed or stops.
#![cfg(unix)]

#[path = "p2d_support.rs"]
mod support;

use std::time::Duration;

use goat2_pen_net::conn::Link as _;
use goat2_pen_node::sessions::{DeskPath, SessionsLane};
use goat2_pen_proto::identity::encode_b64url;
use goat2_pen_proto::noise::PqMode;
use serde_json::{Value, json};
use support::*;

struct Rust {
    node: Node,
}

async fn rust(pq: PqMode) -> Rust {
    let s = scratch("node-a", &[]);
    s.found("node-a");
    let (mut o, log) = options(&s, pq);
    o.signout_every = Duration::from_millis(20);
    let lane = SessionsLane::new();
    Rust {
        node: start(s, o, log, &lane, &[]).await,
    }
}

fn mode(m: PqMode) -> &'static str {
    match m {
        PqMode::Prefer => "prefer",
        PqMode::Require => "require",
        PqMode::Off => "off",
    }
}

impl Rust {
    fn case(
        &self,
        kind: u8,
        pq: &str,
        payload: Value,
        records: usize,
        psk: Option<[u8; 32]>,
    ) -> Value {
        let k = self.node.core.keys();
        json!({
            "nodeId": k.node_id,
            "noisePub": k.noise_pub,
            "kind": kind,
            "psk": psk.map(|p| hex(&p)).unwrap_or_default(),
            "pq": pq,
            "payload": payload,
            "records": records,
        })
    }

    /// Makes the initiator's Noise key a member of the view.
    fn admit(&self, i: &GoInitiator, name: &str) -> String {
        let (c, signer) = forged_card(
            &self.node.mesh_id(),
            &self.node.core.keys().node_id,
            &i.noise_pub,
            name,
        );
        self.node.admit(c);
        signer.sign_pub_b64()
    }

    /// Runs one initiator to its result.
    async fn run(&self, i: GoInitiator) -> Value {
        assert!(self.node.sessions.accept_queue().put(i.conn.clone()).await);
        i.result().await
    }
}

fn service(name: &str, refusal: bool) -> Value {
    let mut p = json!({"v": 1, "stream": "service", "name": name});
    if refusal {
        p["refusal"] = json!(1);
    }
    p
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_session_is_served_and_metered_under_the_handshake_hash() {
    let r = rust(PqMode::Prefer).await;
    let (desk, _held) = EchoDesk::new(usize::MAX);
    r.node.sessions.set_desk(DeskPath::Service, desk.clone());
    let i = GoInitiator::spawn(&r.case(1, "prefer", service("echo", false), 3, None));
    r.admit(&i, "go-member");
    let member = r
        .node
        .core
        .view()
        .member_by_noise(&encode_b64url(&i.noise_pub))
        .unwrap()
        .node_id
        .clone();
    let res = r.run(i).await;
    assert_eq!(res["ok"], true, "{res}");
    assert_eq!(res["hybrid"], true, "{res}");
    assert_eq!(res["records"], 3);
    let hash = res["handshakeHash"].as_str().unwrap().to_owned();
    // Go closes 1000 after its last pong: the meter keeps the closed session with Go's handshake hash as its id
    let sessions = r.node.sessions.clone();
    until("the session is flushed", || {
        sessions.meters().meters().iter().any(|m| m.closed)
    })
    .await;
    let m = r
        .node
        .sessions
        .meters()
        .meters()
        .into_iter()
        .find(|m| m.session_id == hash)
        .expect("metered");
    assert_eq!(m.peer_id, member);
    assert!(m.closed);
    // rx: the KEM ciphertext (1088) and the empty confirmation, then three 6-byte pings; tx: three pongs
    assert_eq!((m.rx_packets, m.rx_bytes), (5, 1088 + 18));
    assert_eq!((m.tx_packets, m.tx_bytes), (3, 18));
    // status on the control socket shows it
    let status = r.node.core.ports().sessions.unwrap().meters();
    assert_eq!(status.len(), 1);
    // the peer was marked seen
    let signer_seen = r
        .node
        .core
        .view()
        .member_by_node_id(&member)
        .unwrap()
        .sign_pub
        .clone();
    assert!(r.node.core.seen(&signer_seen).is_some_and(|s| s.online));
    r.node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pq_prefer_require_and_off_on_both_ends() {
    for rust_mode in [PqMode::Prefer, PqMode::Require, PqMode::Off] {
        let r = rust(rust_mode).await;
        let (desk, _held) = EchoDesk::new(usize::MAX);
        r.node.sessions.set_desk(DeskPath::Service, desk);
        for go_mode in [PqMode::Prefer, PqMode::Require, PqMode::Off] {
            let i = GoInitiator::spawn(&r.case(1, mode(go_mode), service("echo", false), 1, None));
            r.admit(&i, "go-member");
            let res = r.run(i).await;
            let what = format!("rust {} go {}: {res}", mode(rust_mode), mode(go_mode));
            match (rust_mode, go_mode) {
                // a classical initiator under require is refused before admission, 4400
                (PqMode::Require, PqMode::Off) => {
                    assert_eq!(res["ok"], false, "{what}");
                    assert_eq!(res["pqRequired"], Value::Null, "{what}");
                    assert_eq!(res["code"], 4400, "{what}");
                }
                // a classical answer to a requiring initiator is a bad message 2 (it closes 4400)
                (PqMode::Off, PqMode::Require) => {
                    assert_eq!(res["ok"], false, "{what}");
                    assert_eq!(res["pqRequired"], true, "{what}");
                    assert_eq!(res["code"], 4400, "{what}");
                }
                (PqMode::Off, _) | (_, PqMode::Off) => {
                    assert_eq!(res["ok"], true, "{what}");
                    assert_eq!(res["hybrid"], Value::Null, "{what}");
                }
                _ => {
                    assert_eq!(res["ok"], true, "{what}");
                    assert_eq!(res["hybrid"], true, "{what}");
                }
            }
        }
        r.node.stop().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn refusals_follow_go() {
    let r = rust(PqMode::Prefer).await;
    // a non-member asking for goat2 with no registration: explained unregistered (and 4401 without the ask)
    let i = GoInitiator::spawn(&r.case(1, "prefer", service("goat2", true), 0, None));
    let res = r.run(i).await;
    assert_eq!(res["refused"], "unregistered", "{res}");
    let i = GoInitiator::spawn(&r.case(1, "prefer", service("goat2", false), 0, None));
    assert_eq!(r.run(i).await["code"], 4401);
    // a non-member on tcp, and a join nobody serves: 4401
    let i = GoInitiator::spawn(&r.case(
        1,
        "prefer",
        json!({"v": 1, "stream": "tcp", "port": 22}),
        0,
        None,
    ));
    assert_eq!(r.run(i).await["code"], 4401);
    let join = json!({"v": 1, "stream": "join", "invite": "MMv8Icxx-3wWxIZs", "name": "joiner"});
    let i = GoInitiator::spawn(&r.case(3, "prefer", join.clone(), 0, Some([3; 32])));
    assert_eq!(r.run(i).await["code"], 4401);
    // a member stream nobody serves yet: 4404 before message 2, never a 4401 the member could read as a revoke
    let i = GoInitiator::spawn(&r.case(1, "prefer", json!({"v": 1, "stream": "mesh"}), 0, None));
    r.admit(&i, "go-member");
    assert_eq!(r.run(i).await["code"], 4404);
    // a client desk's explained refusal reaches a phone that asks
    r.node.sessions.set_desk(
        DeskPath::Client,
        std::sync::Arc::new(ExplainDesk("unlisted")),
    );
    let i = GoInitiator::spawn(&r.case(1, "prefer", service("goat2", true), 0, None));
    assert_eq!(r.run(i).await["refused"], "unlisted");
    // a join desk's PSK admits the joiner; a wrong PSK fails message 2
    let (desk, _held) = EchoDesk::new(usize::MAX);
    let desk = std::sync::Arc::new(EchoDesk {
        invite: Some("MMv8Icxx-3wWxIZs".into()),
        psk: Some([3; 32]),
        hold_from: usize::MAX,
        held: desk.held.clone(),
        served: desk.served.clone(),
        last: desk.last.clone(),
    });
    r.node.sessions.set_desk(DeskPath::Join, desk.clone());
    let i = GoInitiator::spawn(&r.case(3, "prefer", join.clone(), 2, Some([3; 32])));
    let res = r.run(i).await;
    assert_eq!(
        (res["ok"].clone(), res["hybrid"].clone()),
        (json!(true), json!(true)),
        "{res}"
    );
    let i = GoInitiator::spawn(&r.case(3, "prefer", join, 0, Some([4; 32])));
    let res = r.run(i).await;
    assert_eq!(res["badMessage2"], true, "{res}");
    assert_eq!(desk.served.load(std::sync::atomic::Ordering::SeqCst), 1);
    r.node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_revoke_closes_the_live_session_4401_at_once() {
    let r = rust(PqMode::Prefer).await;
    let (desk, mut held) = EchoDesk::new(1);
    let desk_last = std::sync::Arc::clone(&desk.last);
    r.node.sessions.set_desk(DeskPath::Service, desk);
    let i = GoInitiator::spawn(&r.case(1, "prefer", service("echo", false), 2, None));
    let signer = r.admit(&i, "go-member");
    assert!(r.node.sessions.accept_queue().put(i.conn.clone()).await);
    // pong 0 went back; ping 1 waits for an answer that never comes
    assert_eq!(
        tokio::time::timeout(WAIT, held.recv()).await.unwrap(),
        Some(1)
    );
    let served = desk_last
        .lock()
        .unwrap()
        .clone()
        .expect("the desk's session");
    assert_eq!(served.cut().code(), None);
    r.node.revoke(&signer);
    // cut before the commit returned: the desk's next send fails at once, before the wire close went out
    assert_eq!(served.cut().code(), Some(4401));
    assert_eq!(served.send(b"pong 1").await.unwrap_err().code(), 4401);
    let res = i.result().await;
    assert_eq!(res["code"], 4401, "{res}");
    r.node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_members_non_canonical_payload_is_never_admitted() {
    let r = rust(PqMode::Prefer).await;
    let (desk, _held) = EchoDesk::new(usize::MAX);
    r.node.sessions.set_desk(DeskPath::Service, desk.clone());
    // The payload text goes to the fixture as written (a serde_json Value would sort its members). Go re-marshals it
    // compactly, keeping the order and escaping <, > and &.
    let raw = |payload: &str| {
        let mut c = r
            .case(1, "prefer", service("echo", false), 1, None)
            .to_string();
        assert_eq!(c.pop(), Some('}'));
        format!("{c},\"rawPayload\":{payload}}}")
    };
    // Go reads the last case-variant member (v 2: 4400); a malformed assertion fails Go's decoding (4400); an unused
    // name of two '<' that Go writes 10 bytes longer, then a case-variant V of 10 more bytes (4400 in Go). The phone's
    // decoder reads each as a member's valid payload; the exact length check refuses them the same way.
    for payload in [
        r#"{"v":1,"stream":"service","name":"echo","V":2}"#,
        r#"{"v":1,"stream":"service","name":"echo","assertion":7}"#,
        r#"{"v":1,"stream":"tcp","port":22,"name":"<<","V":12345}"#,
    ] {
        let i = GoInitiator::spawn_text(&raw(payload));
        r.admit(&i, "go-member");
        let res = r.run(i).await;
        assert_eq!(res["code"], 4400, "{payload}: {res}");
    }
    // the same payload written canonically (reordered members included) is admitted
    for payload in [
        r#"{"v":1,"stream":"service","name":"echo"}"#,
        r#"{"name":"echo","stream":"service","v":1}"#,
    ] {
        let i = GoInitiator::spawn_text(&raw(payload));
        r.admit(&i, "go-member");
        let res = r.run(i).await;
        assert_eq!(res["ok"], true, "{payload}: {res}");
    }
    assert_eq!(desk.served.load(std::sync::atomic::Ordering::SeqCst), 2);
    r.node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_fail_closed_state_closes_sessions_and_admits_none() {
    let r = rust(PqMode::Prefer).await;
    let (desk, mut held) = EchoDesk::new(0);
    r.node.sessions.set_desk(DeskPath::Service, desk);
    let i = GoInitiator::spawn(&r.case(1, "prefer", service("echo", false), 1, None));
    r.admit(&i, "go-member");
    assert!(r.node.sessions.accept_queue().put(i.conn.clone()).await);
    assert_eq!(
        tokio::time::timeout(WAIT, held.recv()).await.unwrap(),
        Some(0)
    );
    std::fs::write(r.node.s.home.path("signout.pending"), b"1\n").unwrap();
    let res = i.result().await;
    assert_eq!(res["code"], 4404, "{res}");
    assert!(r.node.core.fail_closed().is_some());
    // nothing is admitted any more: the link closes before message 1 is read
    let i = GoInitiator::spawn(&r.case(1, "prefer", service("echo", false), 0, None));
    assert_eq!(r.run(i).await["code"], 4404);
    r.node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_daemon_stop_closes_live_sessions_4404() {
    let r = rust(PqMode::Prefer).await;
    let (desk, mut held) = EchoDesk::new(0);
    r.node.sessions.set_desk(DeskPath::Service, desk);
    let i = GoInitiator::spawn(&r.case(1, "off", service("echo", false), 1, None));
    r.admit(&i, "go-member");
    assert!(r.node.sessions.accept_queue().put(i.conn.clone()).await);
    assert_eq!(
        tokio::time::timeout(WAIT, held.recv()).await.unwrap(),
        Some(0)
    );
    let core = r.node.core.clone();
    let stop = tokio::spawn(r.node.stop());
    assert_eq!(i.result().await["code"], 4404);
    tokio::time::timeout(WAIT, stop).await.unwrap().unwrap();
    assert!(
        core.ports()
            .sessions
            .unwrap()
            .meters()
            .iter()
            .all(|m| m.closed)
    );
}
