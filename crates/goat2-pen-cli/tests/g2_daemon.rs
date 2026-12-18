//! Gate G2: process ports of the socket-visible scenarios of `pen/internal/daemon/daemon_test.go`, run against a Rust
//! daemon with a Go peer (and the mirror where cheap) on a live Go relay:
//!
//! | Go test | here |
//! |---|---|
//! | `:206` join end to end | `join_admits_in_both_views` |
//! | `:227` two joins racing on one invite | `competing_joins_consume_invite_once` |
//! | `:268` expired invite 4401 | `expired_invite_is_refused` |
//! | `:285` unknown invite id 4401 | `unknown_invite_secret_is_refused` (the CLI does not show that message 2 was never sent) |
//! | `:308` non-member session 4401 | `non_member_session_is_closed_4401` |
//! | `:356` tcp bytes, refused port 4404 | `tcp_echo_and_refused_port` (4 KiB, not Go's 3 MiB) |
//! | `:623` revoke closes live sessions 4401 | `revoke_closes_live_tcp_session` |
//! | `:703` revoke on A reaches a watch on B | `three_nodes_revoke_reaches_watch` |
//! | `:735` uplink return syncs records signed offline | `offline_member_receives_rename_on_return` |
//!
//! Found by G2 and kept as a regression: `revoke_that_leaves_the_node_alone_closes_live_sessions_4401_first`.
#![cfg(unix)]
mod g2_support;
use g2_support::*;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;

fn pair(a: &mut Node, b: &mut Node, relay: &Relay) {
    a.up(&["--relay", &relay.url]);
    b.up(&["--relay", &relay.url]);
    let out = b.join(&a.invite());
    assert!(out.status.success(), "{}", text(&out));
    let mut ids = vec![a.node_id(), b.node_id()];
    ids.sort();
    a.wait_ls("joined", |v| member_ids(v) == ids);
    b.wait_ls("joined", |v| member_ids(v) == ids);
}
#[test]
fn join_admits_in_both_views() {
    for (ia, ib) in [(Impl::Rust, Impl::Go), (Impl::Go, Impl::Rust)] {
        let relay = Relay::start();
        let mut a = Node::new(ia, "a");
        let mut b = Node::new(ib, "b");
        pair(&mut a, &mut b, &relay);
        let va = a.ls();
        let vb = b.ls();
        assert_eq!(va["meshId"], vb["meshId"]);
        assert_eq!(member(&vb, &b.node_id()).unwrap()["admittedByName"], "a");
    }
}
#[test]
fn competing_joins_consume_invite_once() {
    let relay = Relay::start();
    let mut a = Node::new(Impl::Rust, "a");
    let mut b = Node::new(Impl::Go, "b");
    let mut c = Node::new(Impl::Go, "c");
    for n in [&mut a, &mut b, &mut c] {
        n.up(&["--relay", &relay.url]);
    }
    let token = a.invite();
    let (x, y) = std::thread::scope(|s| {
        let bn = &mut b;
        let tok = &token;
        let h = s.spawn(move || bn.join(tok));
        let y = c.join(&token);
        (h.join().unwrap(), y)
    });
    assert_ne!(
        x.status.success(),
        y.status.success(),
        "{} / {}",
        text(&x),
        text(&y)
    );
    let failed = if x.status.success() { &y } else { &x };
    assert!(text(failed).contains("4401"), "{}", text(failed));
    a.wait_ls("one join", |v| member_ids(v).len() == 2);
}
#[test]
fn tcp_echo_and_refused_port() {
    let relay = Relay::start();
    let mut a = Node::new(Impl::Rust, "a");
    let mut b = Node::new(Impl::Go, "b");
    pair(&mut a, &mut b, &relay);
    let echo = TcpEcho::start();
    let id = a.node_id();
    let noise = a.noise_pub();
    let port = echo.port.to_string();
    let mut p = Pipe::start(&b, Impl::Go, &["--node", &id, "--noise", &noise, &port]);
    let payload = vec![0x52; 4096];
    assert_eq!(p.echo(&payload), payload);
    let (code, rest) = p.finish();
    assert_eq!(code, Some(0), "{rest}");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let closed = listener.local_addr().unwrap().port().to_string();
    drop(listener);
    let p = Pipe::start(&b, Impl::Go, &["--node", &id, "--noise", &noise, &closed]);
    let (code, rest) = p.wait_end();
    assert_eq!(code, Some(255), "{rest}");
    // Go pipe translates 4404 into a port-refused diagnostic.
    assert!(rest.contains("refused port"), "{rest}");
}
#[test]
fn revoke_closes_live_tcp_session() {
    let relay = Relay::start();
    let mut a = Node::new(Impl::Rust, "a");
    let mut b = Node::new(Impl::Go, "b");
    pair(&mut a, &mut b, &relay);
    let echo = TcpEcho::start();
    let id = a.node_id();
    let noise = a.noise_pub();
    let port = echo.port.to_string();
    let mut p = Pipe::start(&b, Impl::Go, &["--node", &id, "--noise", &noise, &port]);
    assert_eq!(p.echo(b"live"), b"live");
    let out = a.cli(&["revoke", "b"]);
    assert!(out.status.success(), "{}", text(&out));
    let (code, rest) = p.wait_end();
    assert_eq!(code, Some(255), "{rest}"); // The Go pipe translates 4401 into this diagnostic and does not print the numeric code.
    assert!(rest.contains("did not admit this node"), "{rest}");
}
#[test]
fn offline_member_receives_rename_on_return() {
    let relay = Relay::start();
    let mut a = Node::new(Impl::Rust, "a");
    let mut b = Node::new(Impl::Go, "b");
    pair(&mut a, &mut b, &relay);
    b.down();
    let r = a.op(&json!({"op":"name","name":"alpha"}));
    assert!(r.get("error").is_none(), "{r}");
    b.up(&[]);
    let id = a.node_id();
    b.wait_ls("rename after reconnect", |v| {
        member(v, &id).is_some_and(|m| m["name"] == "alpha")
    });
}
#[test]
fn three_nodes_revoke_reaches_watch() {
    let relay = Relay::start();
    let mut a = Node::new(Impl::Rust, "a");
    let mut b = Node::new(Impl::Go, "b");
    pair(&mut a, &mut b, &relay);
    let mut c = Node::new(Impl::Go, "c");
    c.up(&["--relay", &relay.url]);
    let out = c.join(&b.invite());
    assert!(out.status.success(), "{}", text(&out));
    let id = c.node_id();
    for n in [&a, &b, &c] {
        n.wait_ls("three members", |v| member_ids(v).len() == 3);
    }
    let mut s = UnixStream::connect(b.sock()).unwrap();
    s.set_read_timeout(Some(WAIT)).unwrap();
    s.write_all(b"{\"op\":\"watch\"}\n").unwrap();
    let mut r = BufReader::new(s);
    let mut line = String::new();
    r.read_line(&mut line).unwrap();
    let v: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(member_ids(&v).len(), 3, "{v}");
    let out = a.cli(&["revoke", "c"]);
    assert!(out.status.success(), "{}", text(&out));
    let deadline = std::time::Instant::now() + WAIT;
    loop {
        assert!(
            std::time::Instant::now() < deadline,
            "watch did not report revoke"
        );
        line.clear();
        assert!(r.read_line(&mut line).unwrap() > 0);
        let v: Value = serde_json::from_str(&line).unwrap();
        if revoked_ids(&v).contains(&id) {
            assert_eq!(member_ids(&v).len(), 2);
            assert!(!member_ids(&v).contains(&id));
            break;
        }
    }
}

#[test]
fn expired_invite_is_refused() {
    let relay = Relay::start();
    let mut a = Node::new(Impl::Rust, "a");
    let mut b = Node::new(Impl::Go, "b");
    // Go's founder() keeps its uplink whatever its invites: here the uplink must outlive the expired invite too
    a.up(&["--relay", &relay.url, "--zero-relay-anonymous=false"]);
    b.up(&["--relay", &relay.url]);
    a.wait_status("uplink up", |s| s["uplink"] == "up");
    let invite = a.cli(&["invite", "--auto", "--ttl", "1s"]);
    assert!(invite.status.success(), "{}", text(&invite));
    let output = String::from_utf8(invite.stdout).unwrap();
    let token = output
        .split_whitespace()
        .find(|s| s.starts_with("goat2pen1"))
        .unwrap();
    // Wait for expiry, which is the condition under test, after the invite was issued.
    let expires = std::time::Instant::now() + std::time::Duration::from_millis(1100);
    while std::time::Instant::now() < expires {
        // discipline-allow: test-fixed-sleep the invite's 1 s TTL is the condition under test: the wall clock must pass it before the join
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let result = b.join(token);
    assert!(!result.status.success(), "{}", text(&result));
    assert!(text(&result).contains("4401"), "{}", text(&result));
    assert_eq!(member_ids(&a.ls()).len(), 1);
}

#[test]
fn unknown_invite_secret_is_refused() {
    // daemon_test.go:285: a CLI reports 4401 but does not expose whether Noise message 2 was sent.
    use goat2_pen_proto::{tokens::invite::InviteToken, wire::ChannelTag};
    let relay = Relay::start();
    let mut a = Node::new(Impl::Rust, "a");
    let mut b = Node::new(Impl::Go, "b");
    a.up(&["--relay", &relay.url]);
    b.up(&["--relay", &relay.url]);
    let token = a.invite();
    let mut unknown = InviteToken::parse(ChannelTag::Release, &token).unwrap();
    unknown.secret[0] ^= 1;
    let out = b.join(&unknown.encode(ChannelTag::Release));
    assert!(!out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("4401"), "{}", text(&out));
    assert_eq!(member_ids(&a.ls()).len(), 1);
}

/// daemon_test.go:308 TestNonMemberSessionIsClosed4401: a stranger (a fresh identity no mesh lists) asking a node for a
/// tcp stream is closed 4401. Go is the baseline beside Rust.
#[test]
fn non_member_session_is_closed_4401() {
    for imp in [Impl::Go, Impl::Rust] {
        let relay = Relay::start();
        let mut a = Node::new(imp, "a");
        // a founder alone keeps its uplink only when asked to (Go's founder() in the test has one)
        a.up(&["--relay", &relay.url, "--zero-relay-anonymous=false"]);
        a.wait_status("uplink up", |s| s["uplink"] == "up");
        let got = stranger_session(
            &relay.url,
            &a.node_id(),
            &a.noise_pub(),
            goat2_pen_node::services::Target::Tcp(22),
        );
        assert_eq!(got.map_err(|(code, _)| code), Err(4401), "{}", imp.label());
    }
}

/// A revoke that leaves the node alone also closes its zero-relay gate and halts its uplink. The revoked member's live
/// session must still read the node's 4401 ("did not admit this node") before the relay drops it as offline (4404,
/// "refused port"); Go writes the close before its reach loop runs. Twelve meshes at once under each implementation:
/// before the Rust node waited for its close frames (`runtime/closes.rs`) 2 of 36 such revokes ended 4404.
#[test]
fn revoke_that_leaves_the_node_alone_closes_live_sessions_4401_first() {
    fn one(ia: Impl) -> String {
        let relay = Relay::start();
        let mut a = Node::new(ia, "a");
        let mut b = Node::new(Impl::Go, "b");
        pair(&mut a, &mut b, &relay);
        let echo = TcpEcho::start();
        let port = echo.port.to_string();
        let mut p = Pipe::start(
            &b,
            Impl::Go,
            &["--node", &a.node_id(), "--noise", &a.noise_pub(), &port],
        );
        assert_eq!(p.echo(b"live"), b"live");
        let out = a.cli(&["revoke", "b"]);
        assert!(out.status.success(), "{}", text(&out));
        p.wait_end().1
    }
    for ia in [Impl::Go, Impl::Rust] {
        let runs: Vec<_> = (0..12)
            .map(|_| std::thread::spawn(move || one(ia)))
            .collect();
        for r in runs {
            let rest = r.join().unwrap();
            assert!(
                rest.contains("did not admit this node"),
                "{}: {rest}",
                ia.label()
            );
        }
    }
}

/// Review finding (round 1, P1): a token join whose inviter is offline retries 4404 after 300 ms, 1 s and 2 s
/// (`push.go:189,289-296`); once its cancel fires (the daemon's admission gate cancels it on the fail-closed state and
/// on the stop) it must end at once and dial nothing more, as Go's join ends on `ctx`. The dials are counted by a
/// proxy in front of a live Go relay where the inviter never connected.
#[test]
fn a_cancelled_join_stops_dialing_during_its_retries() {
    use goat2_pen_proto::tokens::invite::InviteToken;
    let relay = Relay::start();
    let proxy = CountingProxy::start(relay.port);
    let inviter = goat2_pen_proto::identity::PenIdentity::generate().unwrap();
    let tok = InviteToken {
        sign_pub: *inviter.sign_pub(),
        noise_pub: *inviter.noise_pub(),
        secret: [3u8; 32].into(),
        relays: vec![format!("http://127.0.0.1:{}", proxy.port)],
    };
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let cancel = goat2_pen_net::clock::Cancel::new();
    let join = {
        let cancel = cancel.clone();
        rt.spawn(async move {
            let me =
                std::sync::Arc::new(goat2_pen_proto::identity::PenIdentity::generate().unwrap());
            goat2_pen_node::wiring::open_join(
                goat2_pen_proto::wire::ChannelTag::Release,
                &goat2_pen_net::socket::NetEnv::system(),
                me,
                goat2_pen_proto::noise::PqMode::Prefer,
                &tok,
                "joiner",
                &cancel,
            )
            .await
            .map(|_| ())
        })
    };
    // the first dial reached the relay (and was answered 4404: nobody is the inviter there)
    let deadline = std::time::Instant::now() + WAIT;
    while proxy.count() == 0 {
        // discipline-allow: test-wall-clock bound of a poll for the first dial, after the relay proved it started
        assert!(
            std::time::Instant::now() < deadline,
            "the join never dialed"
        );
        // discipline-allow: test-fixed-sleep bounded poll of a condition, never a sleep then read
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    cancel.cancel();
    let ended = rt
        .block_on(async { tokio::time::timeout(std::time::Duration::from_millis(500), join).await })
        .expect("the join ended at once on its cancel")
        .unwrap();
    assert_eq!(ended.unwrap_err().to_string(), "context canceled");
    let after = proxy.count();
    // the join returned: nothing of it dials any more; one dial is the first, a second may have been under way
    assert!(after <= 2, "{after} dials");
}
