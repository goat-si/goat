//! Gate G2 / G2b, D7a lifted (Phase 0 blueprint D7a and "Gate G2b"; lane P2-2b): `goat2-pen-rust up --foreground`
//! honours account state (`Options::honour_accounts`), so where G2 proved the D7a refusal in mixed meshes a Rust node
//! now does what the Go binary does: a joined home holding an account file starts and serves the mesh as Go does on a
//! copy of the same home; bound-invite requests are served with Go's answers (`pen/internal/daemon/boundinvite.go`); a
//! sync batch from a Go member that carries an account binding and a revocation, received while a direct session is
//! live, is committed as a Go node commits it (Go's outcome is taken from the same scenario with a Go node); and a
//! pending sign-out on a running node is honoured as Go honours it (`pen/internal/daemon/signout.go:40-64`). The
//! node-level D7a refusal for embedders that keep `honour_accounts` false stays covered by
//! `crates/goat2-pen-node/tests/failclosed.rs`.
#![cfg(unix)]

mod g2_support;

use std::time::{Duration, Instant};

use g2_support::account::*;
use g2_support::*;
use serde_json::{Value, json};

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

/// (a) A joined Rust home (Go or Rust peer) gets one account file at a time; Go starts on a copy of it, then Rust on it:
/// start, status, `account.status`, the peer seeing it online, `ls --json` and the files after `down`, masked, compare.
#[test]
fn g2_d7a_lifted_a_joined_rust_home_with_account_state_starts_and_serves_as_go() {
    for peer in [Impl::Go, Impl::Rust] {
        account_files_start_as_go(peer);
    }
}

/// (b) Bound-invite requests (malformed shapes, a bound invite its subject joins with, one minted with a mintId and
/// cancelled, `invite.status`, `invite.cancel`, `invite.ack`) are sent to a Rust member and to a Go member of the same
/// mesh; their answers (ids, tokens and times masked) are the same, and a plain invite still admits.
#[test]
fn g2_d7a_lifted_bound_invite_requests_are_answered_as_go_answers_them() {
    let relay = Relay::start();
    let mut a = Node::new(Impl::Go, "nodea");
    let mut b = Node::new(Impl::Rust, "nodeb");
    pair(&mut a, &mut b, &relay.url);
    let mut c = Node::new(Impl::Go, "nodec");
    c.up(&["--relay", &relay.url]);
    let out = c.join(&a.invite());
    assert!(out.status.success(), "join c: {}", text(&out));
    let cid = c.node_id();
    b.wait_ls("c known to b", |v| member(v, &cid).is_some());
    let go = bound_invites(&c, &relay.url, "go");
    let rust = bound_invites(&b, &relay.url, "rust");
    report_same("bound invites, Go member vs Rust member", &go, &rust);
}

/// A Go member's account binding (a login key it made up: the record is all the batch needs).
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

/// How long a start is given to bring its uplink up before its state is compared (a refused uplink never comes up).
const SETTLE: Duration = Duration::from_secs(10);

/// Polls `f` until it holds or `within` passes: whether it held.
fn settle(within: Duration, f: impl Fn() -> bool) -> bool {
    let deadline = Instant::now() + within;
    loop {
        if f() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        // discipline-allow: test-fixed-sleep bounded poll of a condition after the child proved it started, never a sleep then read
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The status fields a start decides (no pid, version, features or round-trip times).
fn status_view(s: &Value) -> Value {
    let mut v = serde_json::Map::new();
    for k in [
        "name",
        "nodeId",
        "meshId",
        "members",
        "uplink",
        "direct",
        "directMode",
        "failClosed",
    ] {
        if let Some(x) = s.get(k) {
            v.insert(k.to_owned(), x.clone());
        }
    }
    v.insert("relays".into(), json!(uplinks(s)));
    Value::Object(v)
}

/// `ls --json` without what changes with time (times, presence, traffic, the uplink shown by status).
fn ls_view(v: &Value) -> Value {
    const VOLATILE: [&str; 9] = [
        "since", "lastSeen", "online", "rttMs", "rttAt", "traffic", "uplink", "relay", "path",
    ];
    fn strip(v: &Value) -> Value {
        match v {
            Value::Object(o) => Value::Object(
                o.iter()
                    .filter(|(k, _)| !VOLATILE.contains(&k.as_str()))
                    .map(|(k, x)| (k.clone(), strip(x)))
                    .collect(),
            ),
            Value::Array(a) => Value::Array(a.iter().map(strip).collect()),
            x => x.clone(),
        }
    }
    strip(v)
}

/// (c) A Go member's batch [revoke c, account binding] reaches the Rust node during a live direct session (G2's setup,
/// the relay down). The outcome is Go's: the batch is committed (c revoked, the account bound on b), b keeps serving,
/// and the live session, b's status and `account.status` are a Go b's in the same scenario (`go_b_outcome`).
#[test]
fn g2_d7a_lifted_a_batch_with_a_binding_and_a_revocation_is_committed_as_go_commits_it_during_a_direct_session()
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

    // a comes back (no relay: no push of its own) and pushes: the batch [revoke c, account binding] reaches b; Go's
    // outcome comes from the same scenario with a Go b
    a.up(&[]);
    let m = masker(&a, &b, &c, &relay.url);
    let rust = after_the_batch(&a, &b, &c.node_id(), live, &prog, &m);
    let go = go_b_outcome();
    report_same(
        "the batch during a direct session, Go b vs Rust b",
        &go,
        &rust,
    );
    // committed: mesh.json is no longer what it was before the batch
    assert_ne!(
        std::fs::read(b.pen().join("mesh.json")).unwrap(),
        mesh_before
    );
    // the operator can still stop it
    b.down();
}

/// (d) A pending sign-out (`goat2-pen logout`'s `signout.pending` when no control call reached a daemon) written while a
/// signed-in node runs is honoured within its check interval as Go honours it: the request file goes and the node is
/// signed out. A Go node and a Rust node, each signed in through the Go login service, are compared.
#[test]
fn g2_d7a_lifted_a_pending_sign_out_on_a_running_node_is_honoured_as_go() {
    let pairs = [(Impl::Go, Impl::Go), (Impl::Rust, Impl::Rust)];
    let all = on_topologies(&pairs, |imp, _| pending_sign_out(imp));
    for (t, (imp, _)) in all.iter().zip(pairs) {
        eprintln!("==== {}\n{}", imp.label(), t.join("\n"));
    }
    same_as_go_go(&pairs, &all);
}

fn pending_sign_out(imp: Impl) -> Vec<String> {
    let relay = Relay::start();
    let svc = LoginService::start();
    let mut n = Node::new(imp, "nodea");
    n.set_env("GOAT2_PEN_LOGIN", &svc.url);
    n.up(&["--relay", &relay.url]);
    let mut m = Masker::new();
    m.node(&n, "A");
    m.add(&svc.url, "<LOGIN>");
    m.add(&relay.url, "<RELAY>");
    let out = n.cli(&[
        "login",
        "--login-url",
        &svc.url,
        "--name",
        "nodea",
        "--yes",
        "--no-service",
    ]);
    assert!(out.status.success(), "login: {}", text(&out));
    m.add(n.ls()["meshId"].as_str().unwrap_or_default(), "<MESH>");
    let key = n.ls()["account"]["loginKey"].clone();
    m.add(key["kid"].as_str().unwrap_or_default(), "<KID>");
    m.add(key["pub"].as_str().unwrap_or_default(), "<LOGIN-KEY>");
    let mut t = vec![m.json(
        "account.status signed in",
        &n.op(&json!({"op": "account.status"})),
    )];
    t.push(format!("files signed in {:?}", home_files(&n)));
    std::fs::write(n.pen().join("signout.pending"), b"1\n").unwrap();
    let gone = settle(WAIT, || !n.pen().join("signout.pending").exists());
    t.push(format!("the request was taken: {gone}"));
    let s = settle_op(&n, &json!({"op": "account.status"}), WAIT, |s| {
        s["signedIn"] == false
    });
    t.push(m.json("account.status after", &s));
    t.push(format!("files after {:?}", home_files(&n)));
    let s = n.op(&json!({"op": "status"}));
    t.push(format!("failed closed: {}", s.get("failClosed").is_some()));
    t.push(format!("uplink {}", s["uplink"]));
    n.down();
    t
}

/// The account files a home can hold, each with a body the Go daemon reads.
const ACCOUNT_FILES: [(&str, &[u8]); 8] = [
    ("entitlement.token", b"eyJ0eXAiOiJKV1QifQ.e30.sig\n"),
    ("delete_intent.json", b"{}\n"),
    ("account-signed-out", b""),
    ("account_state.json", b"{\"accountId\":\"acct-g2\"}\n"),
    ("account-deleted.hold", b"1\n"),
    ("signout.pending", b"1\n"),
    ("pending.json", b"{\"pending\":[],\"denied\":{}}\n"),
    (
        "forgets.json",
        b"[{\"nodeId\":\"aaaaaaaaaaaaaaaaaaaaaaaaaa\",\"loginUrl\":\"http://127.0.0.1:1\"}]\n",
    ),
];

fn account_files_start_as_go(peer: Impl) {
    let relay = Relay::start();
    let mut a = Node::new(peer, "nodea");
    let mut b = Node::new(Impl::Rust, "nodeb");
    pair(&mut a, &mut b, &relay.url);
    b.wait_status("b uplink for version sync", |s| s["uplink"] == "up");
    // The initial sync can finish after both membership views agree. Wait for it before copying the home.
    let pushed = a.op(&json!({"op": "push"}));
    assert!(pushed.get("error").is_none(), "{pushed}");
    assert!(
        settle(WAIT, || b.pen().join("versions.json").is_file()),
        "b did not persist the peer's version before restart"
    );
    b.down();
    let mut m = Masker::new();
    m.node(&a, "A");
    m.node(&b, "B");
    m.add(&relay.url, "<RELAY>");
    m.add(a.ls()["meshId"].as_str().unwrap_or_default(), "<MESH>");
    for (file, body) in ACCOUNT_FILES {
        std::fs::write(b.pen().join(file), body).unwrap();
        let mut g = b.copy_as(Impl::Go);
        let mut mg = m.clone();
        mg.add(&g.path().display().to_string(), "<B-HOME>");
        let go = start_and_serve(&mut g, &a, &mg);
        drop(g);
        let rust = start_and_serve(&mut b, &a, &m);
        report_same(
            &format!("peer {}, {file}: Go on a copy vs Rust", peer.label()),
            &go,
            &rust,
        );
        let _ = std::fs::remove_file(b.pen().join(file));
    }
}

/// Starts `n` on its home and reads what it shows (see test (a)), then stops it.
fn start_and_serve(n: &mut Node, a: &Node, m: &Masker) -> Vec<String> {
    let mut t = Vec::new();
    if let Err((code, log)) = n.try_up(&[]) {
        t.push(m.apply(&format!("refused: exit {code:?}: {}", log.trim_end())));
        return t;
    }
    t.push("started".to_owned());
    let s = settle_op(n, &json!({"op": "status"}), SETTLE, |s| s["uplink"] == "up");
    t.push(m.json("status", &status_view(&s)));
    t.push(m.json("account.status", &n.op(&json!({"op": "account.status"}))));
    let idb = n.node_id();
    let online = settle(SETTLE, || {
        member(&a.ls(), &idb).is_some_and(|x| x["online"] == true)
    });
    t.push(format!("the peer sees it online: {online}"));
    t.push(m.json("ls", &ls_view(&n.ls())));
    n.down();
    t.push(format!("files after down: {:?}", home_files(n)));
    t
}

/// Every value that differs between two runs of the bound-invite requests, masked by its member name.
fn bound_view(v: &Value, m: &mut Masker) -> String {
    // the token also stands in the answer's install commands
    m.add(v["token"].as_str().unwrap_or_default(), "<token>");
    const RUN: [&str; 14] = [
        "admit",
        "nonce",
        "token",
        "id",
        "inviteId",
        "expiresAt",
        "createdAt",
        "at",
        "usedAt",
        "joinedAt",
        "updatedAt",
        "nodeId",
        "relay",
        "relays",
    ];
    fn mask(v: &Value) -> Value {
        match v {
            Value::Object(o) => Value::Object(
                o.iter()
                    .map(|(k, x)| {
                        let x = if RUN.contains(&k.as_str()) && !x.is_null() {
                            json!(format!("<{k}>"))
                        } else {
                            mask(x)
                        };
                        (k.clone(), x)
                    })
                    .collect(),
            ),
            Value::Array(a) => Value::Array(a.iter().map(mask).collect()),
            x => x.clone(),
        }
    }
    m.apply(&mask(v).to_string())
}

/// The bound-invite requests to `issuer` (a member of a mesh up on `relay`), and what follows them: the subject of a
/// bound invite joins with it, a minted one is cancelled and acknowledged, and a plain invite admits a Go node.
fn bound_invites(issuer: &Node, relay: &str, run: &str) -> Vec<String> {
    let mut m = Masker::new();
    m.node(issuer, "I");
    m.add(relay, "<RELAY>");
    let mut t = Vec::new();
    for req in [
        json!({"op": "invite", "subject": null}),
        json!({"op": "invite", "subject": "eUrZEw5UtXBmOvcvRAGLDpm5zDqCRoxLVYLjVz5o5bA"}),
        json!({"op": "invite", "mintId": "m1"}),
        json!({"op": "invite", "expiresAt": 1}),
        json!({"op": "invite", "ttlMs": 60000, "subject": "x", "wait": true}),
        json!({"op": "invite.cancel", "id": "x"}),
        json!({"op": "invite.status", "id": "x"}),
        json!({"op": "invite.ack", "id": "x"}),
        json!({"op": "invite.status", "inviteId": "AAAAAAAAAAAAAAAA"}),
    ] {
        t.push(format!("{req} -> {}", bound_view(&issuer.op(&req), &mut m)));
    }
    // a bound invite for a fresh Go node, which joins with it
    let mut d = Node::new(Impl::Go, "noded");
    d.up(&["--relay", relay]);
    m.node(&d, "D");
    let id = d.identity();
    let subject = json!({"signPub": id["signPub"], "noisePub": id["noisePub"], "name": "noded"});
    let r = issuer.op(&json!({"op": "invite", "subject": subject}));
    t.push(format!("bound invite -> {}", bound_view(&r, &mut m)));
    let invite_id = r["id"].as_str().unwrap_or_default().to_owned();
    let status = |t: &mut Vec<String>, m: &mut Masker, what: &str| {
        let s = issuer.op(&json!({"op": "invite.status", "inviteId": invite_id}));
        t.push(format!("{what} -> {}", bound_view(&s, m)));
    };
    status(&mut t, &mut m, "status before the join");
    issuer.wait_status("uplink up for the invite", |s| s["uplink"] == "up");
    let out = d.join(r["token"].as_str().unwrap_or_default());
    // the exit code only: the join prints the mesh's members, which the other run's nodes are among
    t.push(format!("the subject joins: exit {:?}", out.status.code()));
    let did = d.node_id();
    let admitted = settle(WAIT, || member(&issuer.ls(), &did).is_some());
    t.push(format!("the subject is a member: {admitted}"));
    status(&mut t, &mut m, "status after the join");
    // a minted invite, cancelled then acknowledged
    let soon = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
        + 600_000;
    let mint = format!("mint-{run}-1");
    m.add(&mint, "<MINT>");
    let other =
        json!({"signPub": b64url(&[3u8; 32]), "noisePub": b64url(&[4u8; 32]), "name": "nodee"});
    for req in [
        json!({"op": "invite", "subject": other, "mintId": mint, "expiresAt": soon}),
        json!({"op": "invite", "subject": other, "mintId": mint, "expiresAt": soon}),
        json!({"op": "invite.status", "mintId": mint}),
        json!({"op": "invite.cancel", "mintId": mint}),
        json!({"op": "invite.status", "mintId": mint}),
        json!({"op": "invite.ack", "mintId": mint}),
        json!({"op": "invite.status", "mintId": mint}),
    ] {
        let shown = m
            .apply(&req.to_string())
            .replace(&soon.to_string(), "<SOON>");
        t.push(format!(
            "{shown} -> {}",
            bound_view(&issuer.op(&req), &mut m)
        ));
    }
    // a plain invite still admits
    let mut e = Node::new(Impl::Go, "nodee");
    e.up(&["--relay", relay]);
    let out = e.join(&issuer.invite());
    t.push(format!("plain invite join exit {:?}", out.status.code()));
    let eid = e.node_id();
    t.push(format!(
        "admitted: {}",
        settle(WAIT, || member(&issuer.ls(), &eid).is_some())
    ));
    t
}

/// Masks the three nodes of the batch scenario and its relay.
fn masker(a: &Node, b: &Node, c: &Node, relay: &str) -> Masker {
    let mut m = Masker::new();
    m.node(a, "A");
    m.node(b, "B");
    m.node(c, "C");
    m.add(relay, "<RELAY>");
    m.add(a.ls()["meshId"].as_str().unwrap_or_default(), "<MESH>");
    m
}

/// After a's `push` of the batch to b: what b committed, its state, the live session, and whether b still serves.
fn after_the_batch(
    a: &Node,
    b: &Node,
    idc: &str,
    mut live: Pipe,
    prog: &ServiceProgram,
    m: &Masker,
) -> Vec<String> {
    let mut t = Vec::new();
    let idb = b.node_id();
    let pushed = a.op(&json!({"op": "push"}));
    let to_b: Vec<String> = pushed["results"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["nodeId"] == idb.as_str())
        .map(|r| r["result"].to_string())
        .collect();
    t.push(format!("a's push to b: {to_b:?}"));
    let v = b.wait_ls(
        "b committed the batch (c revoked, the account bound)",
        |v| revoked_ids(v).iter().any(|x| x == idc) && v.get("account").is_some(),
    );
    t.push(m.json("b's binding", &v["account"]));
    // ls lists members by node id, and each run's ids are new: compare the masked names in a fixed order
    let masked = |ids: Vec<String>| {
        let mut out: Vec<String> = ids.iter().map(|x| m.apply(x)).collect();
        out.sort();
        out
    };
    t.push(format!(
        "b's members {:?}, revoked {:?}",
        masked(member_ids(&v)),
        masked(revoked_ids(&v))
    ));
    let s = b.op(&json!({"op": "status"}));
    t.push(format!(
        "b failed closed: {}",
        s.get("failClosed").is_some()
    ));
    t.push(format!("b's uplinks: {:?}", uplinks(&s)));
    let mut st = b.op(&json!({"op": "account.status"}));
    if let Some(o) = st.as_object_mut() {
        o.remove("uplink");
    }
    t.push(m.json("b account.status", &st));
    let echoed = live.try_echo(b"after the batch");
    t.push(format!(
        "the live session echoes after the batch: {}",
        echoed == b"after the batch"
    ));
    let (code, _) = live.finish();
    t.push(format!(
        "the live session ends with exit {code:?} once its stdin closes"
    ));
    let mut p = Pipe::start(
        a,
        Impl::Go,
        &["--node", &idb, "--noise", &b.noise_pub(), "@echo"],
    );
    t.push(format!(
        "a new session is ready: {}",
        p.err_line().starts_with("pen-ready v1 ")
    ));
    t.push(format!("its path: {}", p.err_line().trim_end()));
    t.push(format!(
        "it echoes: {}",
        p.try_echo(b"new session") == b"new session"
    ));
    let (code, _) = p.finish();
    t.push(format!("it ends with exit {code:?}"));
    t.push(format!(
        "sessions the program was given: {}",
        prog.identities.lock().unwrap().len()
    ));
    t
}

/// The third test's scenario with a Go b, step for step up to the push (G2's setup): Go's outcome.
fn go_b_outcome() -> Vec<String> {
    let ip =
        lan_ip().expect("the direct session needs a non-loopback address on the default route");
    let mut relay = Relay::start();
    let mut a = Node::new(Impl::Go, "nodea");
    let mut b = Node::new(Impl::Go, "nodeb");
    let mut c = Node::new(Impl::Go, "nodec");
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
    let (idb, idc) = (b.node_id(), c.node_id());
    let mut ids = vec![a.node_id(), idb.clone(), idc.clone()];
    ids.sort();
    for n in [&a, &b, &c] {
        n.wait_ls("three members", |v| member_ids(v) == ids);
    }
    a.wait_ls("b's direct address", |v| {
        member(v, &idb).is_some_and(|m| m["addrs"].as_array().is_some_and(|x| !x.is_empty()))
    });
    b.down();
    relay.kill();
    let out = a.cli(&["revoke", "nodec"]);
    assert!(out.status.success(), "revoke: {}", text(&out));
    let r = a.op(&json!({"op": "login-bind", "account": account()}));
    assert!(r.get("error").is_none(), "login-bind on the Go member: {r}");
    a.down();
    b.up(&[]);
    let prog = ServiceProgram::start("echo", [10u8; 32]);
    let _holder = Holder::start(&b, Impl::Go, &prog);
    let mut live = Pipe::start(
        &a,
        Impl::Go,
        &["--node", &idb, "--noise", &b.noise_pub(), "@echo"],
    );
    assert!(live.err_line().starts_with("pen-ready v1 "));
    // as in the third test: the path class follows the address b serves on ("lan" private, "other" public)
    let direct_url = format!("ws://{}", std::net::SocketAddr::new(ip, port));
    assert_eq!(
        live.err_line().trim_end(),
        goat2_pen_node::services::path_line("direct", &direct_url)
    );
    assert_eq!(live.echo(b"live direct session"), b"live direct session");
    a.up(&[]);
    let m = masker(&a, &b, &c, &relay.url);
    let t = after_the_batch(&a, &b, &idc, live, &prog, &m);
    b.down();
    t
}

/// The files a home holds (sockets, locks and the daemon's pid file left out).
fn home_files(n: &Node) -> Vec<String> {
    let mut f: Vec<String> = std::fs::read_dir(n.pen())
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|f| !f.ends_with(".lock") && f != "daemon.json")
        .collect();
    f.sort();
    f
}
