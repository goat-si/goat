//! Gate G2, paths: uplink failover between two relays and back, the direct LAN path chosen over the relays when it is
//! enabled, and a home whose saved policy requires the hybrid exchange refusing a classical session. Each scenario runs
//! under Go-Go, Go-Rust, Rust-Go and Rust-Rust; each topology's transcript must equal Go-Go's.
#![cfg(unix)]

mod g2_support;

use g2_support::*;
use serde_json::Value;

#[track_caller]
fn per_topology(f: fn(Impl, Impl) -> Vec<String>) {
    let handles: Vec<_> = TOPOLOGIES
        .iter()
        .map(|&(a, b)| {
            std::thread::Builder::new()
                .name(format!("{}-{}", a.label(), b.label()))
                .spawn(move || f(a, b))
                .unwrap()
        })
        .collect();
    let all: Vec<Vec<String>> = handles
        .into_iter()
        .zip(TOPOLOGIES)
        .map(|(h, (a, b))| {
            h.join()
                .unwrap_or_else(|_| panic!("topology {}-{} failed", a.label(), b.label()))
        })
        .collect();
    for (t, (a, b)) in all.iter().zip(TOPOLOGIES).skip(1) {
        assert_eq!(
            t,
            &all[0],
            "topology {}-{} differs from go-go",
            a.label(),
            b.label()
        );
    }
    g2_support::account::record_go("topology", &all[0]);
}

fn note(t: &mut Vec<String>, line: String) {
    eprintln!("[{}] {line}", std::thread::current().name().unwrap_or("?"));
    t.push(line);
}

/// A mesh of `a` (founder) and `b` (joined by `a`'s invite), both up with `args`, converged.
fn pair(a: &mut Node, b: &mut Node, args: &[&str]) {
    a.up(args);
    b.up(args);
    let mut ids = vec![a.node_id(), b.node_id()];
    ids.sort();
    let out = b.join(&a.invite());
    assert!(out.status.success(), "join: {}", text(&out));
    a.wait_ls("b admitted", |v| member_ids(v) == ids);
    b.wait_ls("a known", |v| member_ids(v) == ids);
}

fn uplink(status: &Value, url: &str) -> String {
    status["relays"]
        .as_array()
        .and_then(|rs| rs.iter().find(|r| r["url"] == url))
        .map(|r| r["uplink"].as_str().unwrap_or_default().to_owned())
        .unwrap_or_default()
}

/// The path line of an exact `pipe @echo` from `from` to `to`, after one echo through it.
fn service_path(from: &Node, to: &Node) -> String {
    let mut p = Pipe::start(
        from,
        from.imp,
        &["--node", &to.node_id(), "--noise", &to.noise_pub(), "@echo"],
    );
    let ready = p.err_line();
    assert!(ready.starts_with("pen-ready v1 "), "ready line {ready:?}");
    let path = p.err_line();
    assert_eq!(p.echo(b"through the path"), b"through the path");
    let (code, rest) = p.finish();
    assert_eq!(code, Some(0), "{rest}");
    path.trim_end().to_owned()
}

/// Both nodes keep an uplink on each of two relays; when the first relay dies the sessions run on the second, and when
/// it comes back (and the second dies) they run on the first again.
fn failover(ia: Impl, ib: Impl) -> Vec<String> {
    let mut r1 = Relay::start();
    let mut r2 = Relay::start();
    let mut a = Node::new(ia, "nodea");
    let mut b = Node::new(ib, "nodeb");
    pair(&mut a, &mut b, &["--relay", &r1.url, "--relay", &r2.url]);
    let (u1, u2) = (r1.url.clone(), r2.url.clone());
    let both_up = |s: &Value| uplink(s, &u1) == "up" && uplink(s, &u2) == "up";
    a.wait_status("both uplinks up", both_up);
    b.wait_status("both uplinks up", both_up);
    let prog = ServiceProgram::start("echo", [3u8; 32]);
    let _holder = Holder::start(&b, b.imp, &prog);
    let prog_a = ServiceProgram::start("echo", [8u8; 32]);
    let _holder_a = Holder::start(&a, a.imp, &prog_a);
    let (p1, p2) = (r1.port, r2.port);
    let m = |s: &str| {
        mask(
            s,
            &[
                (format!("127.0.0.1:{p1}"), "<relay1>".into()),
                (format!("127.0.0.1:{p2}"), "<relay2>".into()),
            ],
        )
    };
    let mut t = Vec::new();
    // either relay may win while both are up
    let p = service_path(&a, &b);
    assert!(p.starts_with("pen-path v1 relay "), "{p}");
    note(&mut t, "both up: relay path".into());

    r1.kill();
    a.wait_status("first uplink down", |s| {
        uplink(s, &u1) != "up" && uplink(s, &u2) == "up"
    });
    b.wait_status("first uplink down", |s| {
        uplink(s, &u1) != "up" && uplink(s, &u2) == "up"
    });
    note(&mut t, format!("relay1 down: {}", m(&service_path(&a, &b))));
    note(
        &mut t,
        format!("relay1 down, from b: {}", m(&service_path(&b, &a))),
    );

    r1.restart();
    a.wait_status("first uplink back", both_up);
    b.wait_status("first uplink back", both_up);
    note(&mut t, "relay1 back: both up".into());
    r2.kill();
    a.wait_status("second uplink down", |s| {
        uplink(s, &u1) == "up" && uplink(s, &u2) != "up"
    });
    b.wait_status("second uplink down", |s| {
        uplink(s, &u1) == "up" && uplink(s, &u2) != "up"
    });
    note(&mut t, format!("relay2 down: {}", m(&service_path(&a, &b))));
    t
}

#[test]
fn g2_uplink_failover_between_two_relays_and_back_in_every_topology() {
    per_topology(failover);
}

/// With direct connections off the sessions run over the relay; once both nodes serve a direct listener on this
/// machine's LAN address and sign it in their addrs records, the sessions take the direct path.
fn direct_over_relay(ia: Impl, ib: Impl) -> Vec<String> {
    let ip = lan_ip().expect("G2's direct path needs a non-loopback address on the default route");
    let relay = Relay::start();
    let mut a = Node::new(ia, "nodea");
    let mut b = Node::new(ib, "nodeb");
    pair(&mut a, &mut b, &["--relay", &relay.url]);
    let prog_a = ServiceProgram::start("echo", [4u8; 32]);
    let prog_b = ServiceProgram::start("echo", [5u8; 32]);
    let mut t = Vec::new();
    {
        let _ha = Holder::start(&a, a.imp, &prog_a);
        let _hb = Holder::start(&b, b.imp, &prog_b);
        let m = |s: &str| {
            mask(
                s,
                &[(format!("127.0.0.1:{}", relay.port), "<relay>".into())],
            )
        };
        note(
            &mut t,
            format!("direct off, a to b: {}", m(&service_path(&a, &b))),
        );
        note(
            &mut t,
            format!("direct off, b to a: {}", m(&service_path(&b, &a))),
        );
    }
    a.down();
    b.down();
    for n in [&mut a, &mut b] {
        n.set_env("GOAT2_PEN_DIRECT", &format!("{ip}:0"));
        n.set_env("GOAT2_PEN_DIRECT_ADDRS", &ip.to_string());
    }
    a.up(&[]);
    b.up(&[]);
    let (ida, idb) = (a.node_id(), b.node_id());
    let has_addrs = |id: &str| {
        let id = id.to_owned();
        move |v: &Value| {
            member(v, &id).is_some_and(|m| m["addrs"].as_array().is_some_and(|x| !x.is_empty()))
        }
    };
    let va = a.wait_ls("b's addrs", has_addrs(&idb));
    let vb = b.wait_ls("a's addrs", has_addrs(&ida));
    note(
        &mut t,
        format!(
            "addrs signed: {} {}",
            member(&va, &idb).unwrap()["addrs"]
                .as_array()
                .unwrap()
                .len(),
            member(&vb, &ida).unwrap()["addrs"]
                .as_array()
                .unwrap()
                .len()
        ),
    );
    let _ha = Holder::start(&a, a.imp, &prog_a);
    let _hb = Holder::start(&b, b.imp, &prog_b);
    note(
        &mut t,
        format!("direct on, a to b: {}", direct_path(&a, &b)),
    );
    note(
        &mut t,
        format!("direct on, b to a: {}", direct_path(&b, &a)),
    );
    t
}

/// The path of a session once the direct path is on. The race gives the direct candidates a 100 ms head start before
/// the relays join (`pathrace.go:54-61`, `DIRECT_HEAD_START`), so a direct handshake slowed past it by CPU load may lose
/// to the relay in Go and Rust alike; each attempt is a fresh CLI with no winner cache, and the direct path must win
/// within five. Every attempt carries its echo.
fn direct_path(from: &Node, to: &Node) -> String {
    let mut seen = Vec::new();
    for _ in 0..5 {
        let p = service_path(from, to);
        if p.starts_with("pen-path v1 direct ") {
            return p;
        }
        seen.push(p);
    }
    panic!(
        "{} to {}: the direct path never won: {seen:?}",
        from.name, to.name
    );
}

#[test]
fn g2_direct_lan_path_chosen_over_the_relay_in_every_topology() {
    per_topology(direct_over_relay);
}

/// A home whose saved policy requires the hybrid exchange (`--require-pq` once, then restarts without the flag)
/// refuses a classical session, and still takes a hybrid one.
fn pq_require(ia: Impl, ib: Impl) -> Vec<String> {
    let relay = Relay::start();
    let mut a = Node::new(ia, "nodea");
    let mut b = Node::new(ib, "nodeb");
    pair(&mut a, &mut b, &["--relay", &relay.url]);
    a.down();
    a.up(&["--require-pq"]);
    a.down();
    a.up(&[]);
    let mut t = Vec::new();
    note(
        &mut t,
        format!(
            "marker {:?}",
            std::fs::read_to_string(a.pen().join("pq-require")).unwrap_or_default()
        ),
    );
    let prog = ServiceProgram::start("echo", [6u8; 32]);
    let _h = Holder::start(&a, a.imp, &prog);
    let args = [
        "--node".to_owned(),
        a.node_id(),
        "--noise".into(),
        a.noise_pub(),
        "@echo".into(),
    ];
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    // a classical initiator
    b.set_env("GOAT2_PEN_PQ", "off");
    let p = Pipe::start(&b, b.imp, &args);
    let (code, rest) = p.wait_end();
    note(&mut t, format!("classical to a: {code:?} {rest}"));
    assert_eq!(code, Some(255));
    assert_eq!(
        prog.identities.lock().unwrap().len(),
        0,
        "nothing was delivered"
    );
    // the default (prefer) initiator is hybrid and admitted
    b.set_env("GOAT2_PEN_PQ", "");
    note(
        &mut t,
        format!(
            "hybrid to a: {}",
            mask(
                &service_path(&b, &a),
                &[(format!("127.0.0.1:{}", relay.port), "<relay>".into())]
            )
        ),
    );
    t
}

#[test]
fn g2_a_home_requiring_pq_refuses_a_classical_session_in_every_topology() {
    per_topology(pq_require);
}
