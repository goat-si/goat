//! Gate G2b, Go-Rust-Go round trips of every account file (Phase 0 blueprint "Gate G2b"; P2-G and P2-H NOT RUN
//! lists). A Go daemon writes the files through its own ops and flows against the Go login service run as a process
//! (`account_state.json` and `login-starts.json` by `login`, `entitlement.token` by `entitlement.set`, `pending.json` by a queued and a
//! denied account join, `offers.json` by bound invites, `account-room-state.json` by `account.room.rotate`,
//! `temp-web-revocations.json` by `temp_web.revoke`, `forgets.json` by a revoke the service cannot answer,
//! `account-signed-out` by `logout`, `account-deleted.hold` by `account.delete`, `delete_intent.json` by a deletion the service
//! cannot answer, `joined.json` as `goat2-pen login` leaves it for a running daemon). Then the Go daemon starts on the home
//! and reports its state, the Rust daemon runs on the same home (and repeats the idempotent writes), and the Go daemon
//! runs again: all three reports are equal (masked), and every account file the Rust daemon leaves is byte-equal to the
//! one Go left, wherever Go's own two runs left the same bytes.
#![cfg(unix)]

mod g2_support;

use std::collections::BTreeMap;
use std::time::Duration;

use g2_support::account::*;
use g2_support::*;
use serde_json::{Value, json};

/// The account files of a home (`pen/internal/daemon/account.go:723`, `:979`, `pending.go`, `forgets.go:17`,
/// `account_room_key.go:32`, `temp_web.go:21`, `ops.go:235`, `signout.go:18`) and the invite book.
const FILES: [&str; 14] = [
    "account_state.json",
    "entitlement.token",
    "delete_intent.json",
    "account-signed-out",
    "account-deleted.hold",
    "pending.json",
    "forgets.json",
    "account-room-state.json",
    "temp-web-revocations.json",
    "offers.json",
    "joined.json",
    "signout.pending",
    "login-starts.json",
    "vouches.json",
];

fn snapshot(n: &Node) -> BTreeMap<String, Vec<u8>> {
    FILES
        .iter()
        .filter_map(|f| {
            std::fs::read(n.pen().join(f))
                .ok()
                .map(|b| ((*f).to_owned(), b))
        })
        .collect()
}

/// What a daemon shows of its account state.
fn report(n: &Node, m: &Masker, mint: Option<&str>) -> Vec<String> {
    let mut t = vec![m.json(
        "account.status",
        &account_view(&n.op(&json!({"op": "account.status"})), false),
    )];
    let p = n.op(&json!({"op": "pending"}));
    let list: Vec<Value> = p["pending"]
        .as_array()
        .map(|a| a.iter().map(pending_view).collect())
        .unwrap_or_default();
    t.push(m.json("pending", &json!(list)));
    let ls = ls_view(&n.ls());
    for k in ["account", "locked", "pending", "revoked", "forgets"] {
        t.push(m.json(&format!("ls {k}"), &ls[k]));
    }
    if let Some(mint) = mint {
        let mut s = n.op(&json!({"op": "invite.status", "mintId": mint}));
        if let Some(o) = s.as_object_mut() {
            for k in ["inviteId", "expiresAt"] {
                if o.contains_key(k) {
                    o.insert(k.into(), json!(format!("<{k}>")));
                }
            }
        }
        t.push(m.json("invite.status", &s));
    }
    t.push(m.json("temp_web.list", &n.op(&json!({"op": "temp_web.list"}))));
    t
}

/// Go, then Rust, then Go on `n`'s home (its daemon stopped), each running `rewrites` after its report.
fn round_trip(n: &mut Node, m: &Masker, mint: Option<&str>, rewrites: &[Value], what: &str) {
    let written = snapshot(n);
    eprintln!(
        "==== {what}: Go wrote {:?}",
        written.keys().collect::<Vec<_>>()
    );
    let mut runs = Vec::new();
    for imp in [Impl::Go, Impl::Rust, Impl::Go] {
        n.imp = imp;
        n.up(&[]);
        let mut t = report(n, m, mint);
        for op in rewrites {
            t.push(m.json(&format!("{op}"), &account_view(&n.op(op), false)));
        }
        n.down();
        t.push(format!(
            "files {:?}",
            snapshot(n).keys().collect::<Vec<_>>()
        ));
        runs.push((t, snapshot(n)));
    }
    report_same(
        &format!("{what}: Go, then Rust on its home"),
        &runs[0].0,
        &runs[1].0,
    );
    report_same(
        &format!("{what}: Go, then Rust, then Go again"),
        &runs[0].0,
        &runs[2].0,
    );
    let (go1, rust, go2) = (&runs[0].1, &runs[1].1, &runs[2].1);
    let mut differ = Vec::new();
    for (f, b) in go1 {
        if go2.get(f) == Some(b) && rust.get(f) != Some(b) {
            differ.push(format!(
                "{f}:\n--- go\n{}\n--- rust\n{}",
                m.apply(&String::from_utf8_lossy(b)),
                rust.get(f)
                    .map_or("<absent>".into(), |r| m.apply(&String::from_utf8_lossy(r)))
            ));
        }
    }
    assert!(
        differ.is_empty(),
        "{what}: files the Rust daemon left differ from Go's bytes:\n{}",
        differ.join("\n")
    );
}

fn login(n: &Node, url: &str) {
    let out = n.cli(&[
        "login",
        "--login-url",
        url,
        "--name",
        &n.name,
        "--yes",
        "--no-service",
    ]);
    assert!(out.status.success(), "{} login: {}", n.name, text(&out));
}

fn new_node(name: &str, relay: &str, login_url: &str) -> Node {
    let mut n = Node::new(Impl::Go, name);
    n.set_env("GOAT2_PEN_LOGIN", login_url);
    n.up(&["--relay", relay]);
    n
}

fn mask_node(m: &mut Masker, n: &Node, label: &str) {
    m.node(n, label);
    m.add(
        n.ls()["meshId"].as_str().unwrap_or_default(),
        &format!("<{label}-MESH>"),
    );
}

/// A signed-in founder holding a queued and a denied account request, two bound invites, a rotated room key, a
/// revoked temporary web grant, a forget the service has not answered and an entitlement.
#[test]
fn g2b_a_signed_in_founders_files_round_trip_go_rust_go() {
    let relay = Relay::start();
    let mut svc = LoginService::start();
    let mut a = new_node("nodea", &relay.url, &svc.url);
    let mut m = Masker::new();
    m.add(&svc.url, "<LOGIN>");
    m.add(&relay.url, "<RELAY>");
    login(&a, &svc.url);
    mask_node(&mut m, &a, "A");
    let key = a.ls()["account"]["loginKey"].clone();
    m.add(key["kid"].as_str().unwrap_or_default(), "<KID>");
    m.add(key["pub"].as_str().unwrap_or_default(), "<LOGIN-KEY>");
    // c's request is denied, b's stays queued
    let mut queued = Vec::new();
    for (name, deny) in [("nodec", true), ("nodeb", false)] {
        let n = new_node(name, &relay.url, &svc.url);
        mask_node(&mut m, &n, &name[4..].to_uppercase());
        let bg = Bg::start(
            &n,
            Impl::Go,
            &[
                "login",
                "--login-url",
                &svc.url,
                "--name",
                name,
                "--yes",
                "--no-service",
            ],
        );
        bg.wait_stdout("the mesh is locked");
        let p = wait_op(&a, &json!({"op": "pending"}), "a queued request", |v| {
            v["pending"]
                .as_array()
                .is_some_and(|l| l.iter().any(|p| p["name"] == name))
        });
        if deny {
            let id = p["pending"]
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["name"] == name)
                .unwrap()["id"]
                .clone();
            let out = a.cli(&["deny", id.as_str().unwrap()]);
            assert!(out.status.success(), "deny: {}", text(&out));
        }
        drop(bg);
        queued.push(n);
    }
    // a member joined by invite, to be revoked while the service is down
    let mut d = new_node("noded", &relay.url, &svc.url);
    mask_node(&mut m, &d, "D");
    let out = d.join(&a.invite());
    assert!(out.status.success(), "join d: {}", text(&out));
    let did = d.node_id();
    a.wait_ls("d admitted", |v| member(v, &did).is_some());
    d.down();
    // bound invites: one live, one cancelled
    let mint = "g2b-state-mint";
    let soon = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
        + 3_600_000;
    for (i, mid) in [mint, "g2b-state-cancelled"].into_iter().enumerate() {
        let k = u8::try_from(i).unwrap() + 3;
        let subject = json!({"signPub": b64url(&[k; 32]), "noisePub": b64url(&[k + 10; 32]), "name": format!("bound{i}")});
        let r =
            a.op(&json!({"op": "invite", "subject": subject, "mintId": mid, "expiresAt": soon}));
        assert!(r.get("error").is_none(), "bound invite: {r}");
    }
    let r = a.op(&json!({"op": "invite.cancel", "mintId": "g2b-state-cancelled"}));
    assert!(r.get("error").is_none(), "cancel: {r}");
    // the room key, a temporary web revocation
    eprintln!(
        "account.room.rotate: {}",
        a.op(&json!({"op": "account.room.rotate"}))
    );
    let revoke_grant = json!({"op": "temp_web.revoke", "grantId": "g2b-grant-1"});
    eprintln!("temp_web.revoke: {}", a.op(&revoke_grant));
    // a revoke while the service is down leaves its forget queued
    drop(std::mem::replace(&mut svc, LoginService::start()));
    let out = a.cli(&["revoke", "noded"]);
    assert!(out.status.success(), "revoke d: {}", text(&out));
    let _ = settle_op(&a, &json!({"op": "status"}), Duration::from_secs(5), |_| {
        a.pen().join("forgets.json").exists()
    });
    // the entitlement last: the relay refuses its unsigned token
    let set = json!({"op": "entitlement.set", "token": jwt(r#"{"exp":4102444800,"relayAllowed":true,"tier":"early"}"#)});
    let r = a.op(&set);
    assert!(r.get("error").is_none(), "entitlement.set: {r}");
    a.down();
    round_trip(
        &mut a,
        &m,
        Some(mint),
        &[set, revoke_grant],
        "a signed-in founder",
    );
}

/// `logout`'s `account-signed-out` (and the sign-in fence it keeps).
#[test]
fn g2b_a_signed_out_nodes_files_round_trip_go_rust_go() {
    let relay = Relay::start();
    let svc = LoginService::start();
    let mut n = new_node("nodea", &relay.url, &svc.url);
    let mut m = Masker::new();
    m.add(&svc.url, "<LOGIN>");
    m.add(&relay.url, "<RELAY>");
    login(&n, &svc.url);
    mask_node(&mut m, &n, "A");
    let out = n.cli(&["logout"]);
    assert!(out.status.success(), "logout: {}", text(&out));
    n.down();
    round_trip(&mut n, &m, None, &[], "a signed-out node");
}

/// `account.delete`: completed (the relay hold) and interrupted by a service that does not answer (the intent kept).
#[test]
fn g2b_a_deleted_and_a_deleting_nodes_files_round_trip_go_rust_go() {
    for interrupted in [false, true] {
        let relay = Relay::start();
        let mut svc = LoginService::start();
        let mut n = new_node("nodea", &relay.url, &svc.url);
        let mut m = Masker::new();
        m.add(&svc.url, "<LOGIN>");
        m.add(&relay.url, "<RELAY>");
        login(&n, &svc.url);
        mask_node(&mut m, &n, "A");
        if interrupted {
            drop(std::mem::replace(&mut svc, LoginService::start()));
        }
        let r = n.op(
            &json!({"op": "account.delete", "confirm": true, "confirmPhrase": "DELETE ACCOUNT"}),
        );
        eprintln!("account.delete (interrupted {interrupted}): {r}");
        n.down();
        let what = if interrupted {
            "a deletion the service did not answer"
        } else {
            "a deleted account"
        };
        round_trip(&mut n, &m, None, &[], what);
    }
}

/// `joined.json` as `goat2-pen login` leaves it for a running daemon (`login.go:510-522`): the mesh file Go wrote, adopted by
/// op `adopt` (`ops.go:237-275`) on a Go daemon (a copy of the home) and on a Rust daemon: the same answer, view and files.
#[test]
fn g2b_a_joined_mesh_go_wrote_is_adopted_as_go_adopts_it() {
    let relay = Relay::start();
    let mut n = Node::new(Impl::Go, "nodea");
    n.up(&["--relay", &relay.url]);
    let mut m = Masker::new();
    m.add(&relay.url, "<RELAY>");
    mask_node(&mut m, &n, "A");
    n.down();
    std::fs::copy(n.pen().join("mesh.json"), n.pen().join("joined.json")).unwrap();
    let mut go = n.copy_as(Impl::Go);
    let mut rust = n.copy_as(Impl::Rust);
    let mut runs = Vec::new();
    for node in [&mut go, &mut rust] {
        let mut mm = m.clone();
        mm.add(&node.path().display().to_string(), "<A-HOME>");
        node.up(&[]);
        let mut t = vec![mm.json("adopt", &node.op(&json!({"op": "adopt"})))];
        t.push(mm.json("adopt again", &node.op(&json!({"op": "adopt"}))));
        t.push(mm.json("ls", &ls_view(&node.ls())));
        node.down();
        t.push(format!("files {:?}", home_files(node)));
        runs.push(t);
    }
    report_same("adopt of a joined.json Go wrote", &runs[0], &runs[1]);
}
