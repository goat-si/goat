//! Gate G2, mixed meshes: the same scenario under Go-Go, Go-Rust, Rust-Go and Rust-Rust on isolated homes with a live
//! Go relay, each topology's transcript (masked ids, keys, URLs and ports) compared with Go-Go's.
#![cfg(unix)]

mod g2_support;

use std::net::TcpListener;
use std::sync::Mutex;

use g2_support::*;
use serde_json::{Value, json};

fn names(v: &Value) -> Vec<String> {
    let mut n: Vec<String> = v["members"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|m| m["name"].as_str().unwrap_or_default().to_owned())
                .collect()
        })
        .unwrap_or_default();
    n.sort();
    n
}

/// Runs `f` once per topology on its own thread; returns the transcripts in [`TOPOLOGIES`] order.
fn per_topology(f: fn(Impl, Impl) -> Vec<String>) -> Vec<Vec<String>> {
    let handles: Vec<_> = TOPOLOGIES
        .iter()
        .map(|&(a, b)| {
            std::thread::Builder::new()
                .name(format!("{}-{}", a.label(), b.label()))
                .spawn(move || f(a, b))
                .unwrap()
        })
        .collect();
    handles
        .into_iter()
        .zip(TOPOLOGIES)
        .map(|(h, (a, b))| {
            h.join()
                .unwrap_or_else(|_| panic!("topology {}-{} failed", a.label(), b.label()))
        })
        .collect()
}

/// Every topology's transcript equals Go-Go's.
#[track_caller]
fn same_as_go_go(all: &[Vec<String>]) {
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

/// Go invites and Rust joins (and every other pairing), the views converge, a name and an owner change sync both
/// ways, and both restart from their saved homes into the same mesh.
fn join_sync_restart(ia: Impl, ib: Impl) -> Vec<String> {
    let relay = Relay::start();
    let mut a = Node::new(ia, "nodea");
    let mut b = Node::new(ib, "nodeb");
    a.up(&["--relay", &relay.url]);
    b.up(&["--relay", &relay.url]);
    let (ida, idb) = (a.node_id(), b.node_id());
    let mut ids = vec![ida.clone(), idb.clone()];
    ids.sort();
    let mut t = Vec::new();
    let out = b.join(&a.invite());
    assert!(out.status.success(), "join: {}", text(&out));
    note(&mut t, format!("join exit {:?}", out.status.code()));
    let va = a.wait_ls("b admitted", |v| member_ids(v) == ids);
    let vb = b.wait_ls("a known", |v| member_ids(v) == ids);
    assert_eq!(va["meshId"], vb["meshId"]);
    note(&mut t, format!("members {:?} {:?}", names(&va), names(&vb)));

    // a name change on b, an owner change on a: each reaches the other
    let r = b.op(&json!({"op": "name", "name": "nodeb2"}));
    assert!(r.get("error").is_none(), "name: {r}");
    a.wait_ls("b renamed", |v| {
        member(v, &idb).is_some_and(|m| m["name"] == "nodeb2")
    });
    let r = a.op(&json!({"op": "owner", "ownerName": "Owner Two"}));
    assert!(r.get("error").is_none(), "owner: {r}");
    let sb = b.wait_status("owner synced", |v| v["owner"]["ownerName"] == "Owner Two");
    let sa = a.op(&json!({"op": "status"}));
    let (va, vb) = (a.ls(), b.ls());
    note(
        &mut t,
        format!("after name+owner {:?} {:?}", names(&va), names(&vb)),
    );
    assert_eq!(
        sa["owner"]["ownerName"], sb["owner"]["ownerName"],
        "owner views"
    );
    note(&mut t, format!("owner {}", sb["owner"]["ownerName"]));

    // restart from the saved homes
    a.down();
    b.down();
    a.up(&[]);
    b.up(&[]);
    let va = a.wait_ls("b online after restart", |v| {
        member_ids(v) == ids && member(v, &idb).is_some_and(|m| m["online"] == true)
    });
    let vb = b.wait_ls("a online after restart", |v| {
        member_ids(v) == ids && member(v, &ida).is_some_and(|m| m["online"] == true)
    });
    assert_eq!(va["meshId"], vb["meshId"]);
    assert_eq!(va["records"], vb["records"], "record counts");
    note(
        &mut t,
        format!("restart {:?} {:?} records equal", names(&va), names(&vb)),
    );
    t
}

#[test]
fn g2_join_sync_and_restart_in_every_topology() {
    same_as_go_go(&per_topology(join_sync_restart));
}

/// A mesh of `a` (founder) and `b` (joined by `a`'s invite), both up on `relays`, converged.
fn pair(a: &mut Node, b: &mut Node, relays: &[&str], extra: &[&str]) {
    let mut args: Vec<&str> = Vec::new();
    for r in relays {
        args.extend(["--relay", r]);
    }
    args.extend(extra);
    a.up(&args);
    b.up(&args);
    let mut ids = vec![a.node_id(), b.node_id()];
    ids.sort();
    let out = b.join(&a.invite());
    assert!(out.status.success(), "join: {}", text(&out));
    a.wait_ls("b admitted", |v| member_ids(v) == ids);
    b.wait_ls("a known", |v| member_ids(v) == ids);
}

/// What differs between runs, masked: node ids, keys, mesh id, relay URLs and ports.
fn masks(nodes: &[&Node], relays: &[&Relay], ports: &[(u16, &str)]) -> Vec<(String, String)> {
    let mut m = Vec::new();
    for n in nodes {
        let id = n.identity();
        for k in ["nodeId", "noisePub", "signPub"] {
            m.push((
                id[k].as_str().unwrap().to_owned(),
                format!("<{}.{k}>", n.name),
            ));
        }
        // the short node id the CLI prints
        m.push((
            id["nodeId"].as_str().unwrap()[..8].to_owned(),
            format!("<{}.short>", n.name),
        ));
        if let Some(mesh) = n.ls()["meshId"].as_str() {
            m.push((mesh.to_owned(), "<mesh>".into()));
        }
    }
    for (i, r) in relays.iter().enumerate() {
        m.push((r.url.clone(), format!("<relay{i}>")));
        m.push((format!("127.0.0.1:{}", r.port), format!("<relay{i}addr>")));
    }
    for (p, label) in ports {
        m.push((format!(":{p}"), format!(":<{label}>")));
    }
    m
}

// Both CLIs bind a nonzero local port themselves. Keep other G2 forwards out of the
// release-to-ready gap, and keep automatic listeners and outbound connects on other ports.
static FORWARD_BIND: Mutex<()> = Mutex::new(());

fn ephemeral_ports() -> std::ops::RangeInclusive<u16> {
    #[cfg(target_os = "linux")]
    {
        let range = std::fs::read_to_string("/proc/sys/net/ipv4/ip_local_port_range").unwrap();
        let (low, high) = range.trim().split_once(char::is_whitespace).unwrap();
        low.parse().unwrap()..=high.trim().parse().unwrap()
    }
    #[cfg(not(target_os = "linux"))]
    {
        // Stay below the default dynamic ranges on macOS and BSD.
        32768..=u16::MAX
    }
}

fn reserve_forward_port() -> TcpListener {
    let _guard = FORWARD_BIND.lock().unwrap();
    let ephemeral = ephemeral_ports();
    // Spread concurrent test binaries over the unprivileged ports. Only skip ports
    // already taken at allocation. A child bind failure still fails the test.
    let first = 1024 + (std::process::id() % 30000) as u16;
    for port in (first..=u16::MAX).chain(1024..first) {
        if ephemeral.contains(&port) {
            continue;
        }
        match TcpListener::bind(("127.0.0.1", port)) {
            Ok(listener) => return listener,
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => continue,
            Err(e) => panic!("reserving forward port {port}: {e}"),
        }
    }
    panic!("no free loopback port outside {ephemeral:?}");
}

/// A service registered on each side is reached with `pipe @service` and a TCP port with `forward` from the other,
/// with the same ready, path, forwarding and identity lines in every topology.
fn services_both_ways(ia: Impl, ib: Impl) -> Vec<String> {
    let relay = Relay::start();
    let mut a = Node::new(ia, "nodea");
    let mut b = Node::new(ib, "nodeb");
    pair(&mut a, &mut b, &[&relay.url], &[]);
    let mut t = Vec::new();
    for (server, client, key) in [(&a, &b, [1u8; 32]), (&b, &a, [2u8; 32])] {
        let prog = ServiceProgram::start("echo", key);
        let holder = Holder::start(server, server.imp, &prog);
        let tcp = TcpEcho::start();
        let reservation = reserve_forward_port();
        let local = reservation.local_addr().unwrap().port();
        let m = masks(
            &[&a, &b],
            &[&relay],
            &[(prog.port, "prog"), (tcp.port, "tcp"), (local, "local")],
        );
        // the registration id is random: everything before it is compared
        let reg = holder.registered.trim_end();
        let reg = reg.rsplit_once(' ').map_or(reg, |(head, _)| head);
        note(
            &mut t,
            format!("{} registered: {}", server.name, mask(reg, &m)),
        );
        let mut p = Pipe::start(
            client,
            client.imp,
            &[
                "--node",
                &server.node_id(),
                "--noise",
                &server.noise_pub(),
                "@echo",
            ],
        );
        let ready = p.err_line();
        let path = p.err_line();
        note(
            &mut t,
            format!("{} ready: {}", client.name, mask(ready.trim_end(), &m)),
        );
        note(
            &mut t,
            format!("{} path: {}", client.name, mask(path.trim_end(), &m)),
        );
        assert_eq!(p.echo(b"hello service"), b"hello service");
        let (code, rest) = p.finish();
        note(
            &mut t,
            format!("{} pipe end {code:?} {:?}", client.name, mask(&rest, &m)),
        );
        let ids = prog.identities.lock().unwrap().clone();
        note(
            &mut t,
            format!(
                "{} identity lines: {:?}",
                server.name,
                ids.iter()
                    .map(|l| {
                        // the line's MAC (last word) differs with the nonce
                        let words: Vec<&str> = l.split(' ').collect();
                        mask(&words[..words.len() - 1].join(" "), &m)
                    })
                    .collect::<Vec<_>>()
            ),
        );
        // A competing listener must not have been able to take the port during the pipe checks.
        assert_eq!(
            TcpListener::bind(("127.0.0.1", local))
                .expect_err("forward port was released during service setup")
                .kind(),
            std::io::ErrorKind::AddrInUse
        );
        let target = format!("{}:{}", server.name, tcp.port);
        let fwd = {
            let _guard = FORWARD_BIND.lock().unwrap();
            assert!(!ephemeral_ports().contains(&local));
            drop(reservation);
            Forward::start(client, client.imp, &[&local.to_string(), &target])
        };
        assert_eq!(fwd.local, local);
        note(
            &mut t,
            format!(
                "{} forwarding: {}",
                client.name,
                mask(fwd.line.trim_end(), &m)
            ),
        );
        assert_eq!(fwd.echo(b"hello tcp"), b"hello tcp");
        assert_eq!(fwd.echo(b"second connection"), b"second connection");
        drop(fwd);
        drop(holder);
    }
    t
}

#[test]
fn g2_services_reached_with_pipe_and_forward_in_every_topology() {
    same_as_go_go(&per_topology(services_both_ways));
}

/// Revoke closes the revoked member's live stream with 4401 and reaches the other member; then a member leaves. A
/// fourth member (`noded`) stays throughout: in Go itself a leave from a mesh that it leaves with one member can be
/// reported "no member took the leave", because the last member's zero-relay gate halts its uplink as soon as it
/// merges the leave, and the relay then closes the leaver's session 4404 before its `done` (go-go shows it too).
fn revoke_and_leave(ia: Impl, ib: Impl) -> Vec<String> {
    let relay = Relay::start();
    let mut a = Node::new(ia, "nodea");
    let mut b = Node::new(ib, "nodeb");
    let mut c = Node::new(ib, "nodec");
    let mut d = Node::new(ia, "noded");
    pair(&mut a, &mut b, &[&relay.url], &[]);
    for n in [&mut c, &mut d] {
        n.up(&["--relay", &relay.url]);
        let out = n.join(&a.invite());
        assert!(out.status.success(), "join {}: {}", n.name, text(&out));
    }
    let mut ids = vec![a.node_id(), b.node_id(), c.node_id(), d.node_id()];
    ids.sort();
    for n in [&a, &b, &c, &d] {
        n.wait_ls("four members", |v| member_ids(v) == ids);
    }
    let tcp = TcpEcho::start();
    let m = masks(&[&a, &b, &c, &d], &[&relay], &[(tcp.port, "tcp")]);
    let mut t = Vec::new();
    // a live stream from c to a
    let mut p = Pipe::start(&c, c.imp, &["nodea", &tcp.port.to_string()]);
    assert_eq!(p.echo(b"before the revoke"), b"before the revoke");
    let out = a.cli(&["revoke", "nodec"]);
    note(&mut t, format!("revoke: {}", mask(&text(&out), &m)));
    assert!(out.status.success(), "revoke: {}", text(&out));
    let (code, rest) = p.wait_end();
    note(
        &mut t,
        format!("c's pipe ended {code:?}: {}", mask(&rest, &m)),
    );
    assert_eq!(code, Some(255));
    let cid = c.node_id();
    b.wait_ls("c revoked on b", |v| revoked_ids(v) == vec![cid.clone()]);
    note(&mut t, "b sees c revoked".into());
    // c's next session to a is refused
    let p = Pipe::start(&c, c.imp, &["nodea", &tcp.port.to_string()]);
    let (code, rest) = p.wait_end();
    note(
        &mut t,
        format!("c's next pipe {code:?}: {}", mask(&rest, &m)),
    );

    // b leaves: its daemon ends and a sees it gone
    let bid = b.node_id();
    let out = b.cli(&["leave"]);
    note(&mut t, format!("leave: {}", mask(&text(&out), &m)));
    assert!(out.status.success(), "leave: {}", text(&out));
    let code = b.wait_exit();
    note(&mut t, format!("b's daemon ended {code:?}"));
    let va = a.wait_ls("b left", |v| revoked_ids(v).contains(&bid));
    let mut want = vec![a.node_id(), d.node_id()];
    want.sort();
    assert_eq!(member_ids(&va), want);
    let did = d.node_id();
    d.wait_ls("b left, on d", |v| {
        revoked_ids(v).contains(&bid) && !revoked_ids(v).contains(&did)
    });
    note(&mut t, format!("a members {:?}", names(&va)));
    t
}

#[test]
fn g2_revoke_closes_live_streams_and_leave_in_every_topology() {
    same_as_go_go(&per_topology(revoke_and_leave));
}

/// Adds a line to the transcript and shows it (a failing test prints what happened before).
fn note(t: &mut Vec<String>, line: String) {
    eprintln!("[{}] {line}", std::thread::current().name().unwrap_or("?"));
    t.push(line);
}
