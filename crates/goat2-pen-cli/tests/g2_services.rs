//! Gate G2: process ports of the socket-visible scenarios of `pen/internal/daemon/services_test.go` and
//! `servicedial_test.go`, Rust daemon with a Go peer (and the mirror where cheap) on a live Go relay:
//!
//! | Go test | here |
//! |---|---|
//! | `services_test.go:210` delivered only to the program that passes the proof | `service_dial_stream_and_early_bytes` (a wrong proof: `goat2-pen-node`'s `p2e_deliver`) |
//! | `:254`, `:528` squatter gets only the nonce; register on the control socket | `squatter_receives_only_the_nonce` (Go's dashboard path has no Rust counterpart before P2-I) |
//! | `:297` a replacement closes the old holder | `replacement_closes_old_holder_and_keeps_new_service` |
//! | `:445` unknown service name 4404 after confirmation | `missing_service_closes_after_ready` |
//! | `:461` member delivered, non-member 4401 without a dial | `member_delivered_and_non_member_refused_without_a_dial` |
//! | `:492` revoke closes a delivered connection | `service_revocation_ends_live_stream` |
//! | `servicedial_test.go:142`, `:211` a dial carries a stream, early bytes kept | `service_dial_stream_and_early_bytes` (traffic counters: not exposed) |
//! | `:235` only the exact member | `service_dial_rejects_non_exact_member` |
//! | `:350` the dial ends on a revoke | `service_dial_ends_when_peer_is_revoked` |
//! | `:523` both FINs with a full socket | `service_dial_ends_after_both_fins_with_a_full_socket` |
#![cfg(unix)]
mod g2_support;
use g2_support::*;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;

fn pair(a: &mut Node, b: &mut Node, relay: &Relay) {
    a.up(&["--relay", &relay.url]);
    b.up(&["--relay", &relay.url]);
    let out = b.join(&a.invite());
    assert!(out.status.success(), "{}", text(&out));
    let mut ids = vec![a.node_id(), b.node_id()];
    ids.sort();
    a.wait_ls("members", |v| member_ids(v) == ids);
    b.wait_ls("members", |v| member_ids(v) == ids);
}
fn dial(from: &Node, to: &Node, early: &[u8]) -> (UnixStream, BufReader<UnixStream>, Value) {
    let mut s = UnixStream::connect(from.sock()).unwrap();
    s.set_read_timeout(Some(WAIT)).unwrap();
    s.set_write_timeout(Some(WAIT)).unwrap();
    let mut r = BufReader::new(s.try_clone().unwrap());
    if from.imp == Impl::Rust {
        s.write_all(b"{\"op\":\"status\",\"continue\":true}\n")
            .unwrap();
        let mut line = String::new();
        r.read_line(&mut line).unwrap();
        assert!(line.starts_with("{\"impl\":\"rust\""), "{line}");
    }
    let req =
        json!({"op":"service.dial","nodeId":to.node_id(),"noisePub":to.noise_pub(),"name":"goat2"});
    let mut buf = format!("{req}\n").into_bytes();
    buf.extend_from_slice(early);
    s.write_all(&buf).unwrap();
    let mut line = String::new();
    r.read_line(&mut line).unwrap();
    let v = serde_json::from_str(&line).unwrap();
    (s, r, v)
}
fn frame(data: &[u8]) -> Vec<u8> {
    let mut v = (data.len() as u32).to_be_bytes().to_vec();
    v.extend_from_slice(data);
    v
}
#[test]
fn service_dial_stream_and_early_bytes() {
    // Go also checks in-memory session slots; those internals are not exposed by the process.
    for (ia, ib) in [(Impl::Go, Impl::Rust), (Impl::Rust, Impl::Go)] {
        let relay = Relay::start();
        let mut a = Node::new(ia, "a");
        let mut b = Node::new(ib, "b");
        pair(&mut a, &mut b, &relay);
        let prog = ServiceProgram::start("goat2", [5; 32]);
        let _holder = Holder::start(&a, ia, &prog);
        let mut early = frame(b"early");
        early.extend(frame(b""));
        let (_s, mut r, reply) = dial(&b, &a, &early);
        assert_eq!(reply["t"], "ready", "{reply}");
        assert_eq!(reply["nodeId"], a.node_id());
        assert_eq!(reply["noisePub"], a.noise_pub());
        assert_eq!(reply["path"], format!("pen-path v1 relay {}", relay.url));
        let mut got = [0; 5];
        r.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"early");
        let mut tail = Vec::new();
        r.read_to_end(&mut tail).unwrap();
        assert!(tail.is_empty());
        let ids = prog.identities.lock().unwrap();
        assert_eq!(ids.len(), 1);
        let ident: Value = serde_json::from_str(ids[0].rsplit_once(' ').unwrap().0).unwrap();
        assert_eq!(ident["caller"]["nodeId"], b.node_id());
        assert_eq!(ident["stream"], "goat2");
        drop(ids);
        // servicedial_test.go:195-202: both ends count the stream's 5 bytes each way under the relay that won
        for (node, peer) in [(&b, a.node_id()), (&a, b.node_id())] {
            node.wait_ls("the stream counted at both ends", |v| {
                member(v, &peer).is_some_and(|m| {
                    let t = &m["traffic24h"];
                    t["in"] == 5 && t["out"] == 5 && t["relays"][0]["url"] == relay.url.as_str()
                })
            });
        }
    }
}
#[test]
fn service_dial_rejects_non_exact_member() {
    let relay = Relay::start();
    let mut a = Node::new(Impl::Go, "a");
    let mut b = Node::new(Impl::Rust, "b");
    pair(&mut a, &mut b, &relay);
    let prog = ServiceProgram::start("goat2", [3; 32]);
    let _holder = Holder::start(&a, Impl::Go, &prog);
    for (id, noise, name, kind) in [
        (a.node_id(), b64url(&[9; 32]), "goat2", "refused"),
        ("a".repeat(26), a.noise_pub(), "goat2", "refused"),
        (a.node_id(), a.noise_pub(), "Pen", ""),
        ("x".into(), a.noise_pub(), "goat2", ""),
        (a.node_id(), "short".into(), "goat2", ""),
    ] {
        let v = b.op(&json!({"op":"service.dial","nodeId":id,"noisePub":noise,"name":name}));
        assert_eq!(v["t"].as_str().unwrap_or(""), kind, "{v}");
        assert!(v["error"].as_str().is_some_and(|s| !s.is_empty()), "{v}");
    }
    assert!(prog.identities.lock().unwrap().is_empty());
}
#[test]
fn missing_service_closes_after_ready() {
    let relay = Relay::start();
    let mut a = Node::new(Impl::Rust, "a");
    let mut b = Node::new(Impl::Go, "b");
    pair(&mut a, &mut b, &relay);
    let p = Pipe::start(
        &b,
        Impl::Go,
        &[
            "--node",
            &a.node_id(),
            "--noise",
            &a.noise_pub(),
            "@missing",
        ],
    );
    assert!(p.err_line().starts_with("pen-ready v1 "));
    let (code, rest) = p.wait_end();
    assert_eq!(code, Some(255), "{rest}");
    assert!(rest.contains("4404"), "{rest}");
}
#[test]
fn service_revocation_ends_live_stream() {
    let relay = Relay::start();
    let mut a = Node::new(Impl::Rust, "a");
    let mut b = Node::new(Impl::Go, "b");
    pair(&mut a, &mut b, &relay);
    let prog = ServiceProgram::start("goat2", [3; 32]);
    let _holder = Holder::start(&a, Impl::Rust, &prog);
    let mut p = Pipe::start(
        &b,
        Impl::Go,
        &["--node", &a.node_id(), "--noise", &a.noise_pub(), "@goat2"],
    );
    assert!(p.err_line().starts_with("pen-ready v1 "));
    assert!(p.err_line().starts_with("pen-path v1 "));
    assert_eq!(p.echo(b"live"), b"live");
    let out = a.cli(&["revoke", "b"]);
    assert!(out.status.success(), "{}", text(&out));
    let (code, rest) = p.wait_end();
    assert_eq!(code, Some(255), "{rest}"); // The Go pipe translates 4401 into this diagnostic and does not print the numeric code.
    assert!(rest.contains("did not admit this node"), "{rest}");
}

// services_test.go:254,528: the raw control holder exposes registration and lets a
// deliberately untrusted listener receive the node's challenge. The in-process Go
// dashboard dispatch path is not exposed by this process harness.
#[test]
fn squatter_receives_only_the_nonce() {
    let relay = Relay::start();
    let mut a = Node::new(Impl::Rust, "a");
    let mut b = Node::new(Impl::Go, "b");
    pair(&mut a, &mut b, &relay);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut challenge = String::new();
        reader.read_line(&mut challenge).unwrap();
        stream.write_all(b"not an answer\n").unwrap();
        let mut rest = Vec::new();
        reader.read_to_end(&mut rest).unwrap();
        tx.send((challenge, rest)).unwrap();
    });
    let mut holder = UnixStream::connect(a.sock()).unwrap();
    holder.set_read_timeout(Some(WAIT)).unwrap();
    let mut r = BufReader::new(holder.try_clone().unwrap());
    holder
        .write_all(b"{\"op\":\"status\",\"continue\":true}\n")
        .unwrap();
    let mut line = String::new();
    r.read_line(&mut line).unwrap();
    assert!(line.starts_with("{\"impl\":\"rust\""), "{line}");
    let req = json!({"op":"service.register","name":"goat2","port":port,"key":b64url(&[8;32])});
    writeln!(holder, "{req}").unwrap();
    line.clear();
    r.read_line(&mut line).unwrap();
    let answer: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(answer["t"], "registered", "{answer}");
    let p = Pipe::start(
        &b,
        Impl::Go,
        &["--node", &a.node_id(), "--noise", &a.noise_pub(), "@goat2"],
    );
    assert!(p.err_line().starts_with("pen-ready v1 "));
    let (code, rest) = p.wait_end();
    assert_eq!(code, Some(255), "{rest}");
    assert!(rest.contains("4404"), "{rest}");
    let (challenge, rest) = rx.recv_timeout(WAIT).unwrap();
    worker.join().unwrap();
    assert_eq!(challenge.len(), 53);
    assert!(challenge.starts_with("PENSVC/1 "));
    assert!(goat2_pen_proto::tokens::service::decode_key32(challenge[9..].trim_end()).is_some());
    assert!(rest.is_empty(), "squatter received bytes beyond the nonce");
}

#[test]
fn replacement_closes_old_holder_and_keeps_new_service() {
    // services_test.go:297: the internal ServiceEnded callback is not exposed by the daemon.
    let relay = Relay::start();
    let mut a = Node::new(Impl::Rust, "a");
    let mut b = Node::new(Impl::Go, "b");
    pair(&mut a, &mut b, &relay);
    let first = ServiceProgram::start("goat2", [10; 32]);
    let second = ServiceProgram::start("goat2", [11; 32]);
    let mut old = UnixStream::connect(a.sock()).unwrap();
    old.set_read_timeout(Some(WAIT)).unwrap();
    let mut reader = BufReader::new(old.try_clone().unwrap());
    old.write_all(b"{\"op\":\"status\",\"continue\":true}\n")
        .unwrap();
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert!(line.starts_with("{\"impl\":\"rust\""), "{line}");
    let req =
        json!({"op":"service.register","name":"goat2","port":first.port,"key":b64url(&first.key)});
    writeln!(old, "{req}").unwrap();
    line.clear();
    reader.read_line(&mut line).unwrap();
    let registered: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(registered["t"], "registered");
    let current = Holder::start(&a, Impl::Rust, &second);
    line.clear();
    reader.read_line(&mut line).unwrap();
    let replaced: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(replaced["t"], "replaced");
    assert_eq!(replaced["id"], registered["id"]);
    line.clear();
    assert_eq!(reader.read_line(&mut line).unwrap(), 0);
    let mut pipe = Pipe::start(
        &b,
        Impl::Go,
        &["--node", &a.node_id(), "--noise", &a.noise_pub(), "@goat2"],
    );
    assert!(pipe.err_line().starts_with("pen-ready v1 "));
    assert!(pipe.err_line().starts_with("pen-path v1 "));
    assert_eq!(pipe.echo(b"new"), b"new");
    let (code, rest) = pipe.finish();
    assert_eq!(code, Some(0), "{rest}");
    assert!(first.identities.lock().unwrap().is_empty());
    assert_eq!(second.identities.lock().unwrap().len(), 1);
    drop(current);
    let missing = Pipe::start(
        &b,
        Impl::Go,
        &["--node", &a.node_id(), "--noise", &a.noise_pub(), "@goat2"],
    );
    assert!(missing.err_line().starts_with("pen-ready v1 "));
    let (code, rest) = missing.wait_end();
    assert_eq!(code, Some(255), "{rest}");
    assert!(rest.contains("4404"), "{rest}");
}

#[test]
fn service_dial_ends_when_peer_is_revoked() {
    // servicedial_test.go:350: the Go in-memory dial-session count is not exposed.
    let relay = Relay::start();
    let mut a = Node::new(Impl::Go, "a");
    let mut b = Node::new(Impl::Rust, "b");
    pair(&mut a, &mut b, &relay);
    let prog = ServiceProgram::start("goat2", [15; 32]);
    let _holder = Holder::start(&a, Impl::Go, &prog);
    let (mut s, mut reader, reply) = dial(&b, &a, &[]);
    assert_eq!(reply["t"], "ready", "{reply}");
    s.write_all(&frame(b"live")).unwrap();
    let mut got = [0; 4];
    reader.read_exact(&mut got).unwrap();
    assert_eq!(&got, b"live");
    let out = b.cli(&["revoke", "a"]);
    assert!(out.status.success(), "{}", text(&out));
    let mut tail = Vec::new();
    reader.read_to_end(&mut tail).unwrap();
    assert!(tail.is_empty());
}

/// services_test.go:461 TestAMemberIsDeliveredAndANonMemberGets4401WithoutADial: a member's service stream is delivered,
/// a stranger asking for the same service is refused 4401 and the node never connects to the program for it.
#[test]
fn member_delivered_and_non_member_refused_without_a_dial() {
    for (ia, ib) in [(Impl::Rust, Impl::Go), (Impl::Go, Impl::Rust)] {
        let relay = Relay::start();
        let mut a = Node::new(ia, "a");
        let mut b = Node::new(ib, "b");
        pair(&mut a, &mut b, &relay);
        let prog = ServiceProgram::start("goat", [12; 32]);
        let _holder = Holder::start(&a, ia, &prog);
        let mut p = Pipe::start(
            &b,
            ib,
            &["--node", &a.node_id(), "--noise", &a.noise_pub(), "@goat"],
        );
        assert!(p.err_line().starts_with("pen-ready v1 "));
        assert!(p.err_line().starts_with("pen-path v1 "));
        assert_eq!(p.echo(b"m"), b"m");
        let (code, rest) = p.finish();
        assert_eq!(code, Some(0), "{rest}");
        assert_eq!(prog.identities.lock().unwrap().len(), 1);
        let dialed = prog.accepts.load(std::sync::atomic::Ordering::SeqCst);
        let got = stranger_session(
            &relay.url,
            &a.node_id(),
            &a.noise_pub(),
            goat2_pen_node::services::Target::Service("goat".into()),
        );
        assert_eq!(got.map_err(|(code, _)| code), Err(4401), "{}", ia.label());
        assert_eq!(
            prog.accepts.load(std::sync::atomic::Ordering::SeqCst),
            dialed,
            "{}: the node dialed the program for a non-member",
            ia.label()
        );
    }
}

/// servicedial_test.go:523 TestServiceDialEndsAfterBothFinsWithAFullSocket: a `service.dial` whose caller sends 384 KiB
/// and its FIN and then reads nothing (the member's echo and FIN fill the caller's socket) still ends: on a revoke of
/// the member the dial connection is closed, and on `stop` the daemon returns. The node under test dials (`b`); the
/// in-process slot count Go checks is shown here by the connection's close.
#[test]
fn service_dial_ends_after_both_fins_with_a_full_socket() {
    for how in ["revoke", "stop"] {
        for (ia, ib) in [(Impl::Go, Impl::Rust), (Impl::Rust, Impl::Go)] {
            let relay = Relay::start();
            let mut a = Node::new(ia, "a");
            let mut b = Node::new(ib, "b");
            pair(&mut a, &mut b, &relay);
            let prog = ServiceProgram::start("goat2", [13; 32]);
            let _holder = Holder::start(&a, ia, &prog);
            let (s, r, reply) = dial(&b, &a, &[]);
            assert_eq!(reply["t"], "ready", "{reply}");
            let payload = vec![0x5a; 32 << 10];
            let mut w = s.try_clone().unwrap();
            let writer = std::thread::spawn(move || {
                for _ in 0..12 {
                    if w.write_all(&frame(&payload)).is_err() {
                        return;
                    }
                }
                let _ = w.write_all(&frame(&[]));
            });
            // the program read the whole stream and its FIN
            let deadline = std::time::Instant::now() + WAIT;
            while prog.ends.load(std::sync::atomic::Ordering::SeqCst) == 0 {
                assert!(
                    std::time::Instant::now() < deadline,
                    "the program never got the member's FIN"
                );
                // discipline-allow: test-fixed-sleep bounded poll of a condition after the child proved it started, never a sleep then read
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            if how == "stop" {
                b.down();
            } else {
                let out = b.cli(&["revoke", "a"]);
                assert!(out.status.success(), "{}", text(&out));
                // the dial connection ends: everything it still held, then EOF
                let mut rest = Vec::new();
                let mut r = r;
                let res = r.read_to_end(&mut rest);
                // EOF or a reset both end it; a read timeout (WAIT, set by `dial`) means the dial was kept
                assert!(
                    !matches!(&res, Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut)),
                    "{}-{}: the dial connection stayed open after the revoke: {res:?}",
                    ia.label(),
                    ib.label()
                );
            }
            s.shutdown(std::net::Shutdown::Both).ok();
            writer.join().unwrap();
            drop(s);
        }
    }
}
