//! Gate G2b, accounts (Phase 0 blueprint "Gate G2b"; P2-G NOT RUN list): Go and Rust nodes sign in to one account of
//! the Go login service run as a process (`login` device flow, `pen/internal/cli/login.go:89-545`), and the account join
//! between them on a locked mesh is queued, listed, approved and denied with the `approve` / `deny` verbs
//! (`pen/internal/cli/account.go:15-133`, `pen/internal/daemon/pending.go`); then `entitlement.set`, `account.status` and
//! `logout` (`login.go:480-545`). Each topology (approver, joiner) runs on its own relay and login service; its
//! transcript (ids, keys, fingerprints, mesh ids, URLs, codes and times masked) must equal Go-Go's.
#![cfg(unix)]

mod g2_support;

use g2_support::account::*;
use g2_support::*;
use serde_json::{Value, json};

fn login_args<'a>(url: &'a str, name: &'a str) -> Vec<&'a str> {
    vec![
        "login",
        "--login-url",
        url,
        "--name",
        name,
        "--yes",
        "--no-service",
    ]
}

/// The fingerprint of a node's Noise key, as `approve` takes it.
fn fingerprint_of(n: &Node) -> String {
    let k = goat2_pen_proto::identity::decode_key_32(&n.noise_pub()).unwrap();
    goat2_pen_proto::identity::fingerprint(&k)
}

fn pending_count(v: &Value) -> usize {
    v["pending"].as_array().map_or(0, Vec::len)
}

fn accounts(ia: Impl, ib: Impl) -> Vec<String> {
    let relay = Relay::start();
    let svc = LoginService::start();
    let mut a = Node::new(ia, "nodea");
    let mut b = Node::new(ib, "nodeb");
    let mut c = Node::new(ib, "nodec");
    for n in [&mut a, &mut b, &mut c] {
        n.set_env("GOAT2_PEN_LOGIN", &svc.url);
        n.up(&["--relay", &relay.url]);
    }
    let mut m = Masker::new();
    m.add(&svc.url, "<LOGIN>");
    m.add(&relay.url, "<RELAY>");
    for (n, l) in [(&a, "A"), (&b, "B"), (&c, "C")] {
        m.node(n, l);
        let s = n.op(&json!({"op": "status"}));
        m.add(
            s["meshId"].as_str().unwrap_or_default(),
            &format!("<{l}-MESH>"),
        );
    }
    let mut t = Vec::new();

    // A signs in: its own mesh is bound to the account; then it is locked
    let out = a.cli(&login_args(&svc.url, "nodea"));
    assert!(out.status.success(), "a login: {}", text(&out));
    let key = a.ls()["account"]["loginKey"].clone();
    m.add(key["kid"].as_str().unwrap_or_default(), "<KID>");
    m.add(key["pub"].as_str().unwrap_or_default(), "<LOGIN-KEY>");
    t.push(m.out("a login", &out));
    t.push(m.out("a account", &a.cli(&["account"])));
    t.push(m.out("a lock on", &a.cli(&["lock", "on"])));
    t.push(m.json(
        "a account.status",
        &account_view(&a.op(&json!({"op": "account.status"})), true),
    ));

    // C signs in while A is the account mesh's only member (a joiner's request is queued on whichever member it
    // reaches): it is denied, its request goes, and its next sign-in is refused
    let cl = Bg::start(&c, ib, &login_args(&svc.url, "nodec"));
    cl.wait_stdout("the mesh is locked");
    let p = wait_op(&a, &json!({"op": "pending"}), "c's request queued", |v| {
        pending_count(v) == 1
    });
    let req = p["pending"][0]["id"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    t.push(m.out("a deny", &a.cli(&["deny", &req])));
    t.push(m.json("a pending after deny", &a.op(&json!({"op": "pending"}))));
    drop(cl);
    t.push(m.out("c login again", &c.cli(&login_args(&svc.url, "nodec"))));

    // B signs in to the same account: its request is queued on A, listed, and approved
    let bl = Bg::start(&b, ib, &login_args(&svc.url, "nodeb"));
    bl.wait_stdout("the mesh is locked");
    let p = wait_op(&a, &json!({"op": "pending"}), "b's request queued", |v| {
        pending_count(v) == 1
    });
    t.push(m.json("a pending", &pending_view(&p["pending"][0])));
    t.push(m.out("a approve (list)", &a.cli(&["approve"])));
    t.push(m.json(
        "b account.status queued",
        &account_view(&b.op(&json!({"op": "account.status"})), false),
    ));
    t.push(m.out("a approve", &a.cli(&["approve", &fingerprint_of(&b)])));
    let out = bl.finish(WAIT);
    t.push(m.out("b login", &out));
    let (ida, idb) = (a.node_id(), b.node_id());
    let mut ids = vec![ida, idb];
    ids.sort();
    a.wait_ls("b admitted", |v| member_ids(v) == ids);
    b.wait_ls("b joined a's mesh", |v| member_ids(v) == ids);
    b.wait_status("b's uplink up in a's mesh", |s| s["uplink"] == "up");
    t.push(m.json("a pending after", &a.op(&json!({"op": "pending"}))));
    t.push(m.json(
        "a account.status joined",
        &account_view(&a.op(&json!({"op": "account.status"})), true),
    ));
    t.push(m.json(
        "b account.status joined",
        &account_view(&b.op(&json!({"op": "account.status"})), true),
    ));
    t.push(m.json("b ls account", &b.ls()["account"]));

    // An entitlement on B: its claims are what account.status shows (the relay refuses the unsigned token, so the
    // uplink is left out from here on)
    let tok = jwt(r#"{"exp":4102444800,"relayAllowed":true,"tier":"early","maxHosts":3}"#);
    m.add(&tok, "<JWT>");
    let set = b.op(&json!({"op": "entitlement.set", "token": tok}));
    t.push(m.json("b entitlement.set", &account_view(&set, false)));
    t.push(m.json(
        "b account.status entitled",
        &account_view(&b.op(&json!({"op": "account.status"})), false),
    ));

    // B logs out: it forgets the node at the service and signs the daemon out; it stays in the mesh
    t.push(m.out("b logout", &b.cli(&["logout"])));
    t.push(m.json(
        "b account.status signed out",
        &account_view(&b.op(&json!({"op": "account.status"})), false),
    ));
    t.push(format!("b files {:?}", home_files(&b)));
    let vb = b.ls();
    t.push(format!("b still a member: {}", member_ids(&vb) == ids));
    t
}

#[test]
fn g2b_login_lock_approve_deny_entitlement_and_logout_in_every_topology() {
    let all = per_topology(accounts);
    for (tr, (a, b)) in all.iter().zip(TOPOLOGIES) {
        eprintln!("==== {}-{}\n{}", a.label(), b.label(), tr.join("\n"));
    }
    same_as_go_go(&TOPOLOGIES, &all);
    // the scenario reached its end with the joined pair intact
    assert_eq!(
        all[0].last().map(String::as_str),
        Some("b still a member: true")
    );
}
