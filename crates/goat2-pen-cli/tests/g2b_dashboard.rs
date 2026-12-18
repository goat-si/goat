//! Gate G2b, the dashboard (lane P2-I NOT RUN list, `pen/internal/daemon/dashboard.go`, `pen/internal/cli/dashboard.go`): the
//! `dashboard` verb and op on a node signed in to the Go login service run as a process, a session on the page, the state
//! answer with account requests queued on the node and its members, `approve` and `deny` through the page against the
//! serving account lane, and `dashboard-stop`. Each topology (the page's node, the joiners) runs on its own relay and login
//! service; its transcript (ports, tokens, ids, keys, homes and times masked) must equal Go-Go's.
#![cfg(unix)]

mod g2_support;

use g2_support::account::*;
use g2_support::http::{port_and_token, request};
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

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

/// The state answer without what differs between two running nodes (the clock, pids, relay uplinks, presence and
/// times), queued requests as their stable values and members by name.
fn state_view(v: &Value) -> Value {
    let mut keys: Vec<&String> = v
        .as_object()
        .map(|o| o.keys().collect())
        .unwrap_or_default();
    keys.sort();
    let mut names: Vec<String> = v["members"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|m| m["name"].as_str().unwrap_or_default().to_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    let pending: Vec<Value> = v["pending"]
        .as_array()
        .map(|a| a.iter().map(pending_view).collect())
        .unwrap_or_default();
    let mut rest = serde_json::Map::new();
    for k in ["account", "locked", "approveQuestion", "email"] {
        if let Some(x) = v.get(k) {
            rest.insert(k.to_owned(), x.clone());
        }
    }
    json!({"keys": keys, "members": names, "pending": pending, "rest": rest})
}

/// An answer of the page: its code and body (the masked text).
fn answer(m: &Masker, what: &str, r: Result<g2_support::http::Reply, String>) -> String {
    match r {
        Ok(r) => m.apply(&format!("{what}: {} {}", r.code, r.text().trim_end())),
        Err(e) => format!("{what}: no answer ({e})"),
    }
}

fn dashboard(ia: Impl, ib: Impl) -> Vec<String> {
    let relay = Relay::start();
    let svc = LoginService::start();
    let mut a = Node::new(ia, "nodea");
    let mut b = Node::new(ib, "nodeb");
    let mut c = Node::new(ib, "nodec");
    for n in [&mut a, &mut b, &mut c] {
        n.set_env("GOAT2_PEN_LOGIN", &svc.url);
        n.up(&["--relay", &relay.url]);
    }
    let out = a.cli(&login_args(&svc.url, "nodea"));
    assert!(out.status.success(), "a login: {}", text(&out));
    let mut m = Masker::new();
    m.add(&svc.url, "<LOGIN>");
    m.add(&relay.url, "<RELAY>");
    for (n, l) in [(&a, "A"), (&b, "B"), (&c, "C")] {
        m.node(n, l);
        m.add(
            n.ls()["meshId"].as_str().unwrap_or_default(),
            &format!("<{l}-MESH>"),
        );
    }
    let key = a.ls()["account"]["loginKey"].clone();
    m.add(key["kid"].as_str().unwrap_or_default(), "<KID>");
    m.add(key["pub"].as_str().unwrap_or_default(), "<LOGIN-KEY>");
    let mut t = Vec::new();

    // the verb: one link, valid once for 10 minutes; then the op on the open dashboard
    let out = a.cli(&["dashboard", "--no-open"]);
    let url = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .find(|l| l.starts_with("http://"))
        .unwrap_or_default()
        .to_owned();
    let (port, verb_token) =
        port_and_token(&url).unwrap_or_else(|| panic!("dashboard: {}", text(&out)));
    m.add(&port.to_string(), "<PORT>");
    m.add(&verb_token, "<TOKEN-1>");
    t.push(m.out("dashboard --no-open", &out));
    let file = a.pen().join("dashboard.html");
    let mode = std::fs::metadata(&file)
        .map(|md| std::os::unix::fs::PermissionsExt::mode(&md.permissions()) & 0o777);
    t.push(format!("dashboard.html mode {mode:?}"));
    let op = a.op(&json!({"op": "dashboard"}));
    let (port2, token) = port_and_token(op["url"].as_str().unwrap_or_default()).unwrap_or_default();
    m.add(&port2.to_string(), "<PORT-2>");
    m.add(&token, "<TOKEN-2>");
    let left = op["expiresAt"].as_i64().unwrap_or_default() - now_ms();
    t.push(format!(
        "op dashboard expires within 10 minutes: {}",
        left > 9 * 60_000 && left <= 10 * 60_000
    ));
    let mut shown = op.clone();
    shown["expiresAt"] = json!("<EXPIRES>");
    t.push(m.json("op dashboard", &shown));

    // a session, then the state with a request queued on this node
    let session = request(
        port2,
        "POST",
        "/api/session",
        None,
        Some(&format!("{{\"token\":\"{token}\"}}")),
    );
    let bearer = session
        .as_ref()
        .map(|r| r.json()["bearer"].as_str().unwrap_or_default().to_owned())
        .unwrap_or_default();
    m.add(&bearer, "<BEARER>");
    if let Ok(r) = &session {
        let keys: Vec<String> = r
            .json()
            .as_object()
            .map(|o| o.keys().cloned().collect())
            .unwrap_or_default();
        m.add(r.json()["server"].as_str().unwrap_or_default(), "<SERVER>");
        t.push(format!("session: {} {keys:?}", r.code));
    } else {
        t.push(answer(&m, "session", session.clone()));
    }
    t.push(answer(
        &m,
        "the token again",
        request(
            port2,
            "POST",
            "/api/session",
            None,
            Some(&format!("{{\"token\":\"{token}\"}}")),
        ),
    ));
    // c's request is denied through the page, while this node is the mesh's only member (a joiner's request is
    // queued on whichever member it reaches)
    let cl = Bg::start(&c, ib, &login_args(&svc.url, "nodec"));
    cl.wait_stdout("the mesh is locked");
    let p = wait_op(&a, &json!({"op": "pending"}), "c's request queued", |v| {
        v["pending"].as_array().is_some_and(|l| l.len() == 1)
    });
    let id = p["pending"][0]["id"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let body = json!({"fingerprint": id}).to_string();
    // the answer carries the whole request (its assertion, card and times differ between runs): its stable view
    t.push(
        match request(port2, "POST", "/api/deny", Some(&bearer), Some(&body)) {
            Ok(r) => m.json(
                &format!("deny {}", r.code),
                &pending_view(&r.json()["denied"]),
            ),
            Err(e) => format!("deny: no answer ({e})"),
        },
    );
    drop(cl);
    let bl = Bg::start(&b, ib, &login_args(&svc.url, "nodeb"));
    bl.wait_stdout("the mesh is locked");
    wait_op(&a, &json!({"op": "pending"}), "b's request queued", |v| {
        v["pending"].as_array().is_some_and(|l| l.len() == 1)
    });
    let st = request(port2, "GET", "/api/state", Some(&bearer), None);
    t.push(match st {
        Ok(r) => m.json(&format!("state {}", r.code), &state_view(&r.json())),
        Err(e) => format!("state: no answer ({e})"),
    });

    // approve b through the page; b's sign-in ends a member
    let fp = {
        let k = goat2_pen_proto::identity::decode_key_32(&b.noise_pub()).unwrap();
        goat2_pen_proto::identity::fingerprint(&k)
    };
    let body = json!({"fingerprint": fp}).to_string();
    // the new member's admission time differs between runs
    t.push(
        match request(port2, "POST", "/api/approve", Some(&bearer), Some(&body)) {
            Ok(r) => {
                let mut v = r.json();
                if v["member"]["since"].is_number() {
                    v["member"]["since"] = json!("<SINCE>");
                }
                m.json(&format!("approve {}", r.code), &v)
            }
            Err(e) => format!("approve: no answer ({e})"),
        },
    );
    t.push(m.out("b login", &bl.finish(WAIT)));

    let st = request(port2, "GET", "/api/state", Some(&bearer), None);
    t.push(match st {
        Ok(r) => m.json(&format!("state after {}", r.code), &state_view(&r.json())),
        Err(e) => format!("state after: no answer ({e})"),
    });

    // the stop closes the page and every session
    t.push(m.json("op dashboard-stop", &a.op(&json!({"op": "dashboard-stop"}))));
    t.push(answer(
        &m,
        "state after the stop",
        request(port2, "GET", "/api/state", Some(&bearer), None),
    ));
    t.push(format!("dashboard.html after the stop: {}", file.exists()));
    t.push(m.out("dashboard --stop", &a.cli(&["dashboard", "--stop"])));
    t
}

#[test]
fn g2b_dashboard_link_state_approve_deny_and_stop_in_every_topology() {
    let all = per_topology(dashboard);
    for (tr, (a, b)) in all.iter().zip(TOPOLOGIES) {
        eprintln!("==== {}-{}\n{}", a.label(), b.label(), tr.join("\n"));
    }
    same_as_go_go(&TOPOLOGIES, &all);
}
