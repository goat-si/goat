//! Gate G2, D7a (Phase 0 blueprint D7a) in mixed meshes: a Rust node's home that holds account or deletion state is
//! refused before any effect; a bound-invite request is refused without effect; and a sync batch from a Go member that
//! carries an account binding and a revocation, received while a direct session is live, puts the Rust node in the
//! fail-closed state: the live session is closed, nothing of the batch is committed, and no relay or direct admission,
//! dial or mutation follows.
#![cfg(unix)]

mod g2_support;

use std::collections::BTreeMap;
use std::path::Path;

use g2_support::*;
use serde_json::{Value, json};

/// Every file of a folder (not the control socket), with its length and a hash of its bytes.
fn files(dir: &Path) -> BTreeMap<String, (usize, u64)> {
    use std::hash::{Hash as _, Hasher as _};
    let mut out = BTreeMap::new();
    for e in std::fs::read_dir(dir).unwrap() {
        let e = e.unwrap();
        if e.file_type().unwrap().is_file() {
            let b = std::fs::read(e.path()).unwrap();
            let mut h = std::collections::hash_map::DefaultHasher::new();
            b.hash(&mut h);
            out.insert(
                e.file_name().to_string_lossy().into_owned(),
                (b.len(), h.finish()),
            );
        }
    }
    out
}

fn pair(a: &mut Node, b: &mut Node, relay: &str) {
    a.up(&["--relay", relay]);
    b.up(&["--relay", relay]);
    let mut ids = vec![a.node_id(), b.node_id()];
    ids.sort();
    let out = b.join(&a.invite());
    assert!(out.status.success(), "join: {}", text(&out));
    a.wait_ls("b admitted", |v| member_ids(v) == ids);
    b.wait_ls("a known", |v| member_ids(v) == ids);
}

#[test]
fn g2_d7a_a_joined_rust_home_with_account_state_is_refused_before_any_effect() {
    for peer in [Impl::Go, Impl::Rust] {
        let relay = Relay::start();
        let mut a = Node::new(peer, "nodea");
        let mut b = Node::new(Impl::Rust, "nodeb");
        pair(&mut a, &mut b, &relay.url);
        b.down();
        for (file, body) in [
            ("entitlement.token", &b"eyJ0eXAiOiJKV1QifQ.e30.sig\n"[..]),
            ("delete_intent.json", b"{}\n"),
            ("account-signed-out", b""),
            ("account_state.json", b"{\"accountId\":\"acct-g2\"}\n"),
        ] {
            std::fs::write(b.pen().join(file), body).unwrap();
            let before = files(&b.pen());
            let (code, log) = b.try_up(&[]).expect_err("the start is refused");
            assert_eq!(code, Some(1), "{file}: {log}");
            assert!(
                log.contains(file),
                "{file}: the refusal names the file: {log}"
            );
            assert_eq!(files(&b.pen()), before, "{file}: the home is unchanged");
            assert!(!b.sock().exists(), "{file}: no control socket");
            std::fs::remove_file(b.pen().join(file)).unwrap();
        }
        // the same home, without the file, serves the mesh again
        b.up(&[]);
        let ida = a.node_id();
        b.wait_ls("a online again", |v| {
            member(v, &ida).is_some_and(|m| m["online"] == true)
        });
    }
}

#[test]
fn g2_d7a_a_bound_invite_request_is_refused_without_effect() {
    let relay = Relay::start();
    let mut a = Node::new(Impl::Go, "nodea");
    let mut b = Node::new(Impl::Rust, "nodeb");
    pair(&mut a, &mut b, &relay.url);
    let mesh_before = std::fs::read(b.pen().join("mesh.json")).unwrap();
    let ls_before = b.ls();
    for req in [
        json!({"op": "invite", "subject": null}),
        json!({"op": "invite", "subject": "eUrZEw5UtXBmOvcvRAGLDpm5zDqCRoxLVYLjVz5o5bA"}),
        json!({"op": "invite", "mintId": "m1"}),
        json!({"op": "invite", "expiresAt": 1}),
        json!({"op": "invite", "ttlMs": 60000, "subject": "x", "wait": true}),
    ] {
        let r = b.op(&req);
        assert_eq!(r, json!({"error": "unknown op \"invite\""}), "{req}");
    }
    for op in ["invite.cancel", "invite.status", "invite.ack"] {
        let r = b.op(&json!({"op": op, "id": "x"}));
        assert_eq!(r, json!({"error": format!("unknown op \"{op}\"")}), "{op}");
    }
    assert!(!b.pen().join("offers.json").exists(), "no invite was made");
    assert_eq!(
        std::fs::read(b.pen().join("mesh.json")).unwrap(),
        mesh_before
    );
    assert_eq!(b.ls()["records"], ls_before["records"]);
    // a plain invite still works, and its join is admitted
    let mut c = Node::new(Impl::Go, "nodec");
    c.up(&["--relay", &relay.url]);
    let out = c.join(&b.invite());
    assert!(
        out.status.success(),
        "join through the Rust node: {}",
        text(&out)
    );
    let cid = c.node_id();
    a.wait_ls("c admitted by b reaches a", |v| member(v, &cid).is_some());
}

/// A Go member's account binding (a login key it made up: the record is all D7a looks at).
fn account() -> Value {
    let key = [9u8; 32];
    json!({
        "loginUrl": "http://127.0.0.1:1",
        "loginKey": {"kid": goat2_pen_proto::login::login_kid(&key), "pub": b64url(&key)},
        "sub": "1001"
    })
}

fn uplinks(s: &Value) -> Vec<String> {
    s["relays"]
        .as_array()
        .map(|rs| {
            rs.iter()
                .map(|r| r["uplink"].as_str().unwrap_or_default().to_owned())
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn g2_d7a_a_batch_with_a_binding_and_a_revocation_fails_the_rust_node_closed_during_a_direct_session()
 {
    let ip =
        lan_ip().expect("G2's direct session needs a non-loopback address on the default route");
    let mut relay = Relay::start();
    let mut a = Node::new(Impl::Go, "nodea");
    let mut b = Node::new(Impl::Rust, "nodeb");
    let mut c = Node::new(Impl::Go, "nodec");
    // a fixed port, so the address b signed stays the one it serves after its restart
    let port = std::net::TcpListener::bind((ip, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    b.set_env("GOAT2_PEN_DIRECT", &format!("{ip}:{port}"));
    b.set_env("GOAT2_PEN_DIRECT_ADDRS", &ip.to_string());
    pair(&mut a, &mut b, &relay.url);
    c.up(&["--relay", &relay.url]);
    let out = c.join(&a.invite());
    assert!(out.status.success(), "join c: {}", text(&out));
    let (ida, idb, idc) = (a.node_id(), b.node_id(), c.node_id());
    let mut ids = vec![ida.clone(), idb.clone(), idc.clone()];
    ids.sort();
    for n in [&a, &b, &c] {
        n.wait_ls("three members", |v| member_ids(v) == ids);
    }
    a.wait_ls("b's direct address", |v| {
        member(v, &idb).is_some_and(|m| m["addrs"].as_array().is_some_and(|x| !x.is_empty()))
    });

    // b is offline (and the relay is down) while a revokes c and binds an account: b and c hold neither record
    b.down();
    relay.kill();
    let out = a.cli(&["revoke", "nodec"]);
    assert!(out.status.success(), "revoke: {}", text(&out));
    let r = a.op(&json!({"op": "login-bind", "account": account()}));
    assert!(r.get("error").is_none(), "login-bind on the Go member: {r}");
    let va = a.ls();
    assert!(revoked_ids(&va).contains(&idc));
    assert!(
        va.get("account").is_some(),
        "a's mesh binds the account: {va:#}"
    );
    // a's daemon stops too, and the relay stays down, so nothing reaches b until a pushes on purpose over the direct
    // path (a Go node pushes by itself when an uplink comes up, daemon.go:1110-1114; with no relay it never does)
    a.down();

    // b comes back; a's CLI opens a direct session to it (no daemon of a runs)
    b.up(&[]);
    let prog = ServiceProgram::start("echo", [10u8; 32]);
    let _holder = Holder::start(&b, Impl::Rust, &prog);
    let mesh_before = std::fs::read(b.pen().join("mesh.json")).unwrap();
    let mut live = Pipe::start(
        &a,
        Impl::Go,
        &["--node", &idb, "--noise", &b.noise_pub(), "@echo"],
    );
    assert!(live.err_line().starts_with("pen-ready v1 "));
    // the path class follows the address b serves on (`DirectClass`, both Pens): "lan" for a private one, "other"
    // when the default route has a public address, as on a self-hosted runner with a public interface
    let direct_url = format!("ws://{}", std::net::SocketAddr::new(ip, port));
    assert_eq!(
        live.err_line().trim_end(),
        goat2_pen_node::services::path_line("direct", &direct_url)
    );
    assert_eq!(live.echo(b"live direct session"), b"live direct session");
    assert!(b.ls().get("account").is_none());

    // a comes back (no relay: no push of its own) and pushes: the batch [revoke c, account binding] reaches b
    a.up(&[]);
    let pushed = a.op(&json!({"op": "push"}));
    let s = b.wait_status("b failed closed", |s| s.get("failClosed").is_some());
    // the Go member's push to b, the one that carried the batch, was not taken: its session ended with a close, the
    // session's 4404 (the fail-closed cut, P2-D decision 2), the sync's 4507 ("not kept"), or 1006 when the same
    // transition's stop of the direct listener drops the socket first (Go has no fail-closed state to compare with).
    // Go reports a direct path's close code with its directClose text.
    let results = pushed["results"].as_array().cloned().unwrap_or_default();
    let to_b: Vec<&Value> = results
        .iter()
        .filter(|r| r["nodeId"] == idb.as_str())
        .collect();
    assert_eq!(to_b.len(), 1, "{pushed}");
    assert!(
        [
            "error: direct path: closed 4404",
            "error: direct path: closed 4507",
            "error: direct path: closed 1006"
        ]
        .contains(&to_b[0]["result"].as_str().unwrap_or_default()),
        "{pushed}"
    );
    let reason = s["failClosed"].as_str().unwrap().to_owned();
    assert!(
        reason.contains("account") || reason.contains("mesh"),
        "{reason}"
    );
    // the live direct session was closed
    let (code, rest) = live.wait_end();
    assert_eq!(code, Some(255), "the live session ended: {rest}");
    // nothing of the batch was committed: mesh.json is byte for byte what it was (c still a member, no binding)
    assert_eq!(
        std::fs::read(b.pen().join("mesh.json")).unwrap(),
        mesh_before
    );
    // `ls` is not served any more either; it says why
    let out = b.cli(&["ls", "--json"]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("this node failed closed"),
        "{}",
        text(&out)
    );
    // no relay admission: the configured relay is listed, halted
    assert_eq!(uplinks(&s), ["fail-closed"], "{s:#}");
    assert_eq!(s["relays"][0]["url"], relay.url.as_str(), "{s:#}");
    // no mutation and no dial: every op but status, stop and impl.yield is refused with the reason
    for req in [
        json!({"op": "name", "name": "renamed"}),
        json!({"op": "push"}),
        json!({"op": "invite"}),
        json!({"op": "revoke", "subject": "x"}),
        json!({"op": "direct.set", "mode": "lan"}),
        json!({"op": "service.dial", "nodeId": ida, "noisePub": a.noise_pub(), "name": "echo"}),
    ] {
        let r = b.op(&req);
        assert_eq!(
            r["error"].as_str().unwrap_or_default(),
            format!("this node failed closed: {reason}"),
            "{req}"
        );
    }
    // no direct admission: a new session to b is not served
    let p = Pipe::start(
        &a,
        Impl::Go,
        &["--node", &idb, "--noise", &b.noise_pub(), "@echo"],
    );
    let (code, rest) = p.wait_end();
    assert_eq!(code, Some(255), "{rest}");
    assert!(
        prog.identities.lock().unwrap().len() == 1,
        "only the first session was delivered"
    );
    assert_eq!(
        std::fs::read(b.pen().join("mesh.json")).unwrap(),
        mesh_before
    );
    // stop still works (the operator's way back to Go)
    b.down();
}

/// Review finding (round 1, P1), through the daemon: a join whose inviter is offline is in its 4404 retries (300 ms,
/// 1 s, 2 s) when the node fails closed (`signout.pending`, checked every second): the admission gate cancels the join,
/// which answers at once without the inviter's 4404 text, and no dial follows the fail-closed state.
#[test]
fn g2_d7a_failing_closed_cancels_a_join_under_way() {
    use goat2_pen_proto::tokens::invite::InviteToken;
    let relay = Relay::start();
    let proxy = CountingProxy::start(relay.port);
    let mut b = Node::new(Impl::Rust, "nodeb");
    b.up(&["--relay", &relay.url]);
    let inviter = goat2_pen_proto::identity::PenIdentity::generate().unwrap();
    let tok = InviteToken {
        sign_pub: *inviter.sign_pub(),
        noise_pub: *inviter.noise_pub(),
        secret: [4u8; 32].into(),
        relays: vec![format!("http://127.0.0.1:{}", proxy.port)],
    }
    .encode(goat2_pen_proto::wire::ChannelTag::Release);
    std::thread::scope(|s| {
        let joining =
            s.spawn(|| b.op(&json!({"op": "join", "token": tok.as_str(), "name": "nodeb"})));
        let deadline = std::time::Instant::now() + WAIT;
        while proxy.count() == 0 {
            // discipline-allow: test-wall-clock bound of a poll for the join's first dial, after the daemon was ready
            assert!(
                std::time::Instant::now() < deadline,
                "the join never dialed"
            );
            // discipline-allow: test-fixed-sleep bounded poll of a condition, never a sleep then read
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        std::fs::write(b.pen().join("signout.pending"), b"").unwrap();
        let answer = joining.join().unwrap();
        let dials = proxy.count();
        let err = answer["error"].as_str().unwrap_or_default().to_owned();
        assert!(!err.is_empty(), "the join failed: {answer}");
        assert!(
            !err.contains("4404"),
            "the join ran its retries to the end: {err}"
        );
        let s = b.op(&json!({"op": "status"}));
        assert!(s.get("failClosed").is_some(), "{s}");
        // nothing of the join is left to dial: the count stays where the answer found it
        assert_eq!(proxy.count(), dials);
    });
}
