//! Gate G2b, phones (Phase 0 blueprint "Gate G2b"; P2-H NOT RUN list): phone admission by the node over a live Go
//! relay, Go node versus Rust node. A goat2 registration (`service register goat2` holder, its ops on stdin,
//! `pen/internal/daemon/clientops.go`) lists phones; a listed phone is admitted with its identity line (J), an unlisted
//! one is refused (explained `unlisted` once the list is vouched), the addrs ask is answered (`directaddrs.go:26-80`), a
//! fifth session of one phone replaces the oldest with 4409 (`roamPhone`), dropping the phone from the list closes its
//! sessions with 4401, and a pairing through the registration's invite carries the SAS of the phone's own handshake
//! (`accept.go:109-183`, `clients.go:258-261`); with the Rust phone (`goat2-pen-proto`'s initiator) and the Go reference
//! phone (`phoneoracle`). Then the account room key ops on a signed-in node, and temporary web grants end to end
//! (`pen/internal/daemon/temp_web.go`). Each node's transcript (keys, ids, ports, URLs and times masked) must equal the
//! Go node's.
#![cfg(unix)]

mod g2_support;

use g2_support::account::*;
use g2_support::phone::*;
use g2_support::*;
use goat2_pen_node::clients::grant::{TEMP_WEB_SCOPE, transcript};
use goat2_pen_proto::identity::{PenIdentity, encode_b64url};
use goat2_pen_proto::login::TempWebGrantV1;
use goat2_pen_proto::noise::{KIND_JOIN, KIND_SESSION, pair_sas};
use serde_json::{Value, json};

fn goat2() -> Value {
    json!({"v": 1, "stream": "service", "name": "goat2", "refusal": 1})
}

fn outcome(r: &Result<RustPhone, Refused>) -> String {
    match r {
        Ok(_) => "admitted".to_owned(),
        Err(e) => format!("refused {e:?}"),
    }
}

/// The identity lines the program got so far, from the `n`th on, once there are `want` (bounded).
fn j_lines(prog: &ServiceProgram, want: usize) -> Vec<String> {
    let deadline = std::time::Instant::now() + WAIT;
    loop {
        let got = prog.identities.lock().unwrap().clone();
        if got.len() >= want || std::time::Instant::now() >= deadline {
            return got;
        }
        // discipline-allow: test-fixed-sleep bounded poll of a condition after the child proved it started, never a sleep then read
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

/// An identity line (J): its JSON, and the MAC after it present or not.
fn j_parts(line: &str) -> (Value, bool) {
    match line.rsplit_once(' ') {
        Some((j, mac)) => (
            serde_json::from_str(j).unwrap_or(Value::String(j.to_owned())),
            !mac.is_empty(),
        ),
        None => (Value::String(line.to_owned()), false),
    }
}

/// A J line, masked.
fn j_view(line: Option<&String>, m: &Masker) -> String {
    match line {
        Some(l) => {
            let (v, mac) = j_parts(l);
            m.json(&format!("J (with its MAC: {mac})"), &v)
        }
        None => "J none".to_owned(),
    }
}

/// A J line with its pairing SAS checked against the phone's handshake hash and then masked.
fn pairing_line(line: &str, hh: &[u8; 32], m: &Masker) -> String {
    let (mut v, _) = j_parts(line);
    let sas_ok = v["pairing"]["sas"] == encode_b64url(&pair_sas(hh)).as_str();
    if v["pairing"]["sas"].is_string() {
        v["pairing"]["sas"] = json!("<SAS>");
    }
    m.json(
        &format!("pairing J line (SAS of the phone's handshake: {sas_ok})"),
        &v,
    )
}

fn decode_hex32(s: &str) -> [u8; 32] {
    let mut out = [0u8; 32];
    for (i, o) in out.iter_mut().enumerate() {
        *o = s
            .get(2 * i..2 * i + 2)
            .and_then(|h| u8::from_str_radix(h, 16).ok())
            .unwrap_or_default();
    }
    out
}

fn phones(imp: Impl, _: Impl) -> Vec<String> {
    let relay = Relay::start();
    let mut n = Node::new(imp, "nodea");
    n.up(&["--relay", &relay.url, "--zero-relay-anonymous=false"]);
    n.wait_status("uplink up", |s| s["uplink"] == "up");
    let (node_id, noise) = (n.node_id(), n.noise_pub());
    let node_noise = goat2_pen_proto::identity::decode_key_32(&noise).unwrap();
    let mut m = Masker::new();
    m.node(&n, "N");
    m.add(&relay.url, "<RELAY>");
    m.add(n.ls()["meshId"].as_str().unwrap_or_default(), "<MESH>");
    let prog = ServiceProgram::start("goat2", [21u8; 32]);
    let mut holder = Holder::start(&n, imp, &prog);
    let reg_id = holder
        .registered
        .split_whitespace()
        .nth(4)
        .unwrap_or_default()
        .to_owned();
    m.add(&reg_id, "<REG>");
    let mut t = vec![m.apply(holder.registered.trim_end())];
    let phones: Vec<([u8; 32], PenIdentity)> = (0..6).map(|_| new_phone()).collect();
    for (i, (_, p)) in phones.iter().enumerate() {
        m.add(&p.noise_pub_b64(), &format!("<P{i}-NOISE>"));
        m.add(&p.sign_pub_b64(), &format!("<P{i}-SIGN>"));
        m.add(&p.node_id(), &format!("<P{i}-ID>"));
    }
    let open = |p: &PenIdentity, kind: u8, payload: &Value, psk: Option<[u8; 32]>| {
        RustPhone::open(&relay.url, &node_id, node_noise, p, kind, payload, psk)
    };
    let (p0, p1) = (&phones[0].1, &phones[1].1);

    // no list yet, then a listed and vouched phone 0
    t.push(format!(
        "phone 0 before any list: {}",
        outcome(&open(p0, KIND_SESSION, &goat2(), None))
    ));
    // a client id is 26 base32 characters (clientops.go): the phone's own node id
    let entry =
        |i: usize| json!({"id": phones[i].1.node_id(), "noisePub": phones[i].1.noise_pub_b64()});
    t.push(
        m.apply(&holder.send(&json!({"op": "service.clients", "gen": 1, "clients": [entry(0)]}))),
    );
    t.push(m.apply(&holder.send(&json!({"op": "service.clients.vouch", "gen": 1}))));
    t.push(format!(
        "unlisted phone 1: {}",
        outcome(&open(p1, KIND_SESSION, &goat2(), None))
    ));
    let mut first = open(p0, KIND_SESSION, &goat2(), None);
    t.push(format!("listed phone 0: {}", outcome(&first)));
    let j = j_lines(&prog, 1);
    t.push(j_view(j.first(), &m));
    if let Ok(s) = first.as_mut() {
        t.push(format!(
            "echo {:?}",
            s.echo(b"phone 0")
                .map(|b| String::from_utf8_lossy(&b).into_owned())
        ));
    }

    // the addrs ask: one record, then a normal close
    let mut a = open(p0, KIND_SESSION, &json!({"v": 1, "stream": "addrs"}), None);
    t.push(format!("addrs ask: {}", outcome(&a)));
    if let Ok(s) = a.as_mut() {
        let rec = s
            .recv_raw()
            .map(|b| String::from_utf8_lossy(&b).into_owned());
        t.push(m.apply(&format!("addrs record {rec:?}, then closed {}", s.closed())));
    }
    drop(a);

    // roam: a fifth session of phone 0 replaces the oldest
    let mut more: Vec<RustPhone> = Vec::new();
    for i in 0..4 {
        match open(p0, KIND_SESSION, &goat2(), None) {
            Ok(s) => more.push(s),
            Err(e) => t.push(format!("session {} of phone 0 refused {e:?}", i + 2)),
        }
    }
    t.push(format!("{} more sessions of phone 0 admitted", more.len()));
    if let Ok(s) = first.as_mut() {
        t.push(format!("the oldest session closed {}", s.closed()));
    }
    for (i, s) in more.iter_mut().enumerate() {
        t.push(format!(
            "session {} echoes {:?}",
            i + 2,
            s.echo(b"roam").map(|b| b.len())
        ));
    }

    // dropping phone 0 from the list closes its sessions
    t.push(
        m.apply(&holder.send(&json!({"op": "service.clients", "gen": 2, "clients": [entry(2)]}))),
    );
    for (i, s) in more.iter_mut().enumerate() {
        t.push(format!(
            "session {} after the revocation closed {}",
            i + 2,
            s.closed()
        ));
    }
    t.push(format!(
        "phone 0 again: {}",
        outcome(&open(p0, KIND_SESSION, &goat2(), None))
    ));

    // pairing through the registration's invite
    let id = encode_b64url(&[9u8; 12]);
    let psk = [33u8; 32];
    let invite = |id: &str| json!({"op": "service.invite", "id": id, "psk": encode_b64url(&psk), "expiresAt": now_ms() + 600_000});
    t.push(m.apply(&holder.send(&invite(&id))));
    let before = j_lines(&prog, 0).len();
    let payload = json!({"v": 1, "stream": "service-pair", "invite": id, "name": "goat2"});
    let pair = open(&phones[3].1, KIND_JOIN, &payload, Some(psk));
    t.push(format!("pairing phone 3: {}", outcome(&pair)));
    let j = j_lines(&prog, before + 1);
    if let (Ok(s), Some(line)) = (&pair, j.get(before)) {
        t.push(pairing_line(line, &s.handshake_hash, &m));
    }
    t.push(format!(
        "pairing with a wrong key: {}",
        outcome(&open(&phones[4].1, KIND_JOIN, &payload, Some([1u8; 32])))
    ));

    let burned = holder.lines.recv_timeout(WAIT).expect("invite-burned event");
    assert_eq!(
        serde_json::from_str::<Value>(&burned).unwrap(),
        json!({"t": "invite-burned", "id": id})
    );
    t.push(m.apply(&burned));

    // the Go reference phone: listed, unlisted, and a pairing
    t.push(m.apply(
        &holder.send(&json!({"op": "service.clients", "gen": 3, "clients": [entry(2), entry(5)]})),
    ));
    let before = j_lines(&prog, 0).len();
    let r = go_phone(
        &relay.url,
        "client",
        &phones[5].0,
        &case(&node_id, &noise, KIND_SESSION, goat2(), None),
        &[],
        || { j_lines(&prog, before + 1); },
    );
    t.push(format!(
        "Go phone 5 listed: ok {} code {} refused {}",
        r["ok"], r["code"], r["refused"]
    ));
    t.push(j_view(j_lines(&prog, before + 1).get(before), &m));
    let r = go_phone(
        &relay.url,
        "client",
        &phones[4].0,
        &case(&node_id, &noise, KIND_SESSION, goat2(), None),
        &[],
        || {},
    );
    t.push(format!(
        "Go phone 4 unlisted: ok {} code {} refused {}",
        r["ok"], r["code"], r["refused"]
    ));
    let id2 = encode_b64url(&[10u8; 12]);
    t.push(m.apply(&holder.send(&invite(&id2))));
    let before = j_lines(&prog, 0).len();
    let payload = json!({"v": 1, "stream": "service-pair", "invite": id2, "name": "goat2"});
    let r = go_phone(
        &relay.url,
        "client",
        &phones[4].0,
        &case(&node_id, &noise, KIND_JOIN, payload, Some(psk)),
        &[],
        || { j_lines(&prog, before + 1); },
    );
    t.push(format!(
        "Go phone 4 pairing: ok {} code {}",
        r["ok"], r["code"]
    ));
    let hh = decode_hex32(r["handshakeHash"].as_str().unwrap_or_default());
    if let Some(line) = j_lines(&prog, before + 1).get(before) {
        t.push(pairing_line(line, &hh, &m));
    }
    t
}

#[test]
fn g2b_phones_are_admitted_roamed_revoked_and_paired_as_by_go() {
    let pairs = [(Impl::Go, Impl::Go), (Impl::Rust, Impl::Rust)];
    let all = on_topologies(&pairs, phones);
    for (t, (imp, _)) in all.iter().zip(pairs) {
        eprintln!("==== {} node\n{}", imp.label(), t.join("\n"));
    }
    same_as_go_go(&pairs, &all);
}

/// The account room key ops (`pen/internal/daemon/account_room_key.go`) on a node signed in through the Go login
/// service: `account.room.rotate`, then `account.room.key` for a listed phone and for an unknown caller.
fn room_keys(imp: Impl, _: Impl) -> Vec<String> {
    let relay = Relay::start();
    let svc = LoginService::start();
    let mut n = Node::new(imp, "nodea");
    n.set_env("GOAT2_PEN_LOGIN", &svc.url);
    n.up(&["--relay", &relay.url]);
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
    let mut m = Masker::new();
    m.node(&n, "N");
    m.add(&relay.url, "<RELAY>");
    m.add(&svc.url, "<LOGIN>");
    m.add(n.ls()["meshId"].as_str().unwrap_or_default(), "<MESH>");
    let prog = ServiceProgram::start("goat2", [22u8; 32]);
    let mut holder = Holder::start(&n, imp, &prog);
    let (_, p) = new_phone();
    m.add(&p.noise_pub_b64(), "<P-NOISE>");
    holder.send(&json!({"op": "service.clients", "gen": 1, "clients": [{"id": p.node_id(), "noisePub": p.noise_pub_b64()}]}));
    /// The key material and times of a room key answer, masked by member name.
    fn keyless(v: &Value) -> Value {
        match v {
            Value::Object(o) => Value::Object(
                o.iter()
                    .map(|(k, x)| {
                        let low = k.to_ascii_lowercase();
                        let secret = low.contains("key")
                            || low.ends_with("at")
                            || low.contains("id") && x.is_string();
                        (
                            k.clone(),
                            if secret && (x.is_string() || x.is_number()) {
                                json!(format!("<{k}>"))
                            } else {
                                keyless(x)
                            },
                        )
                    })
                    .collect(),
            ),
            Value::Array(a) => Value::Array(a.iter().map(keyless).collect()),
            x => x.clone(),
        }
    }
    let mut t = Vec::new();
    for req in [
        json!({"op": "account.room.key", "callerNoisePub": p.noise_pub_b64(), "callerPairedAt": ""}),
        json!({"op": "account.room.rotate"}),
        json!({"op": "account.room.key", "callerNoisePub": p.noise_pub_b64(), "callerPairedAt": ""}),
        json!({"op": "account.room.key", "callerNoisePub": encode_b64url(&[7u8; 32]), "callerPairedAt": ""}),
        json!({"op": "account.room.rotate", "revokePhones": true}),
    ] {
        t.push(m.json(&m.apply(&req.to_string()), &keyless(&n.op(&req))));
    }
    t.push(format!(
        "account-room-state.json written: {}",
        n.pen().join("account-room-state.json").exists()
    ));
    t
}

#[test]
fn g2b_room_keys_on_a_signed_in_node_answer_as_go() {
    let pairs = [(Impl::Go, Impl::Go), (Impl::Rust, Impl::Rust)];
    let all = on_topologies(&pairs, room_keys);
    for (t, (imp, _)) in all.iter().zip(pairs) {
        eprintln!("==== {} node\n{}", imp.label(), t.join("\n"));
    }
    same_as_go_go(&pairs, &all);
}

/// A grant for `browser` to reach `node_id`, signed by the approver `phone` (the node tests' builder,
/// `crates/goat2-pen-node/tests/p2h_flows.rs`; `login.VerifyTempWebGrantV1Signature` over Go's transcript).
fn grant(
    phone: &PenIdentity,
    browser: &PenIdentity,
    (account, mesh, node_id): (&str, &str, &str),
    session: &str,
    nonce: &str,
) -> TempWebGrantV1 {
    let now = u64::try_from(now_ms()).unwrap();
    let mut g = TempWebGrantV1 {
        v: 1,
        grant_id: format!("g-{session}-{nonce}"),
        account_id: account.into(),
        mesh_id: mesh.into(),
        target_node_id: node_id.into(),
        session_id: session.into(),
        nonce: nonce.into(),
        origin: "https://app.trygoat.ai".into(),
        web_sign_pub: browser.sign_pub_b64(),
        web_noise_pub: browser.noise_pub_b64(),
        scope: TEMP_WEB_SCOPE.into(),
        issued_at_ms: now,
        expires_at_ms: now + 3_600_000,
        idle_timeout_ms: 300_000,
        approver_phone_id: phone.node_id(),
        approver_sign_pub: phone.sign_pub_b64(),
        browser_label: "Firefox".into(),
        ..TempWebGrantV1::default()
    };
    g.sig = encode_b64url(&phone.sign_ed25519(&transcript(&g).unwrap()).unwrap());
    g
}

/// The goat2 payload carrying `g`.
fn with_grant(g: &TempWebGrantV1) -> Value {
    let mut p = goat2();
    p["tempWebGrant"] = serde_json::to_value(g).unwrap();
    p
}

/// Times (members ending in `Ms`) masked: they are the clock's.
fn timeless(v: &Value) -> Value {
    match v {
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, x)| {
                    let t = k.ends_with("Ms") && x.is_number();
                    (
                        k.clone(),
                        if t {
                            json!(format!("<{k}>"))
                        } else {
                            timeless(x)
                        },
                    )
                })
                .collect(),
        ),
        Value::Array(a) => Value::Array(a.iter().map(timeless).collect()),
        x => x.clone(),
    }
}

/// A J line with its times masked.
fn j_timeless(line: Option<&String>, m: &Masker) -> String {
    match line {
        Some(l) => {
            let (v, mac) = j_parts(l);
            m.json(&format!("J (with its MAC: {mac})"), &timeless(&v))
        }
        None => "J none".to_owned(),
    }
}

fn temp_web(imp: Impl, _: Impl) -> Vec<String> {
    let relay = Relay::start();
    let svc = LoginService::start();
    let mut n = Node::new(imp, "nodea");
    n.set_env("GOAT2_PEN_LOGIN", &svc.url);
    n.up(&["--relay", &relay.url]);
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
    n.wait_status("uplink up", |s| s["uplink"] == "up");
    let (node_id, noise) = (n.node_id(), n.noise_pub());
    let node_noise = goat2_pen_proto::identity::decode_key_32(&noise).unwrap();
    let mesh = n.ls()["meshId"].as_str().unwrap_or_default().to_owned();
    let mut m = Masker::new();
    m.node(&n, "N");
    m.add(&relay.url, "<RELAY>");
    m.add(&svc.url, "<LOGIN>");
    m.add(&mesh, "<MESH>");
    // the approver phone, listed with its signing key through a real holder; two browser keys
    let prog = ServiceProgram::start("goat2", [23u8; 32]);
    let mut holder = Holder::start(&n, imp, &prog);
    let (_, phone) = new_phone();
    let (_, browser) = new_phone();
    let (go_key, go_browser) = new_phone();
    for (p, l) in [(&phone, "PHONE"), (&browser, "WEB"), (&go_browser, "GOWEB")] {
        m.add(&p.noise_pub_b64(), &format!("<{l}-NOISE>"));
        m.add(&p.sign_pub_b64(), &format!("<{l}-SIGN>"));
        m.add(&p.node_id(), &format!("<{l}-ID>"));
    }
    let entry = json!({"id": phone.node_id(), "noisePub": phone.noise_pub_b64(), "signPub": phone.sign_pub_b64()});
    let mut t = vec![
        m.apply(&holder.send(&json!({"op": "service.clients", "gen": 1, "clients": [entry]}))),
    ];
    let at = (SUB, mesh.as_str(), node_id.as_str());
    let open = |who: &PenIdentity, g: &TempWebGrantV1| {
        RustPhone::open(
            &relay.url,
            &node_id,
            node_noise,
            who,
            KIND_SESSION,
            &with_grant(g),
            None,
        )
    };

    // admitted end to end: the temporary web identity line, then the stream
    let g1 = grant(&phone, &browser, at, "s1", "n1");
    let mut first = open(&browser, &g1);
    t.push(format!("the browser with a grant: {}", outcome(&first)));
    t.push(j_timeless(j_lines(&prog, 1).first(), &m));
    if let Ok(s) = first.as_mut() {
        t.push(format!(
            "echo {:?}",
            s.echo(b"web")
                .map(|b| String::from_utf8_lossy(&b).into_owned())
        ));
    }
    let list = n.op(&json!({"op": "temp_web.list"}));
    t.push(m.json("temp_web.list", &timeless(&list)));
    // the same grant again is the live session's reconnect; a new session on the spent nonce is a replay
    let mut again = open(&browser, &g1);
    t.push(format!(
        "the same grant again (a reconnect): {}",
        outcome(&again)
    ));
    t.push(format!(
        "a replayed nonce: {}",
        outcome(&open(&browser, &grant(&phone, &browser, at, "s2", "n1")))
    ));
    t.push(format!(
        "the grant from another key: {}",
        outcome(&open(&go_browser, &g1))
    ));
    let stranger = new_phone().1;
    t.push(format!(
        "a grant of an unlisted phone: {}",
        outcome(&open(&browser, &grant(&stranger, &browser, at, "s3", "n3")))
    ));
    let mut forged = grant(&phone, &browser, at, "s4", "n4");
    forged.idle_timeout_ms = 600_000;
    t.push(format!(
        "a field changed after signing: {}",
        outcome(&open(&browser, &forged))
    ));

    // the Go reference initiator as a browser, its grant encoded by Go
    let before = j_lines(&prog, 0).len();
    let g5 = grant(&phone, &go_browser, at, "s5", "n5");
    let r = go_phone(
        &relay.url,
        "client",
        &go_key,
        &case(&node_id, &noise, KIND_SESSION, with_grant(&g5), None),
        &[],
        || { j_lines(&prog, before + 1); },
    );
    t.push(format!(
        "the Go browser with a grant: ok {} code {} refused {}",
        r["ok"], r["code"], r["refused"]
    ));
    t.push(j_timeless(j_lines(&prog, before + 1).get(before), &m));

    // the ops: refusals, then a revocation that closes the live sessions of s1 with 4401
    for req in [
        json!({"op": "temp_web.revoke"}),
        json!({"op": "temp_web.revoke", "sessionId": "bad id"}),
        json!({"op": "temp_web.revoke", "sessionId": "s1"}),
    ] {
        t.push(m.json(&req.to_string(), &n.op(&req)));
    }
    for (what, s) in [("first", &mut first), ("reconnected", &mut again)] {
        if let Ok(s) = s.as_mut() {
            t.push(format!("the {what} session of s1 closed {}", s.closed()));
        }
    }
    t.push(format!(
        "the revoked grant again: {}",
        outcome(&open(&browser, &g1))
    ));
    for req in [
        json!({"op": "temp_web.revoke", "grantId": g5.grant_id}),
        json!({"op": "temp_web.revoke", "all": true}),
        json!({"op": "temp_web.list"}),
    ] {
        t.push(m.json(&req.to_string(), &timeless(&n.op(&req))));
    }
    t.push(format!(
        "the revoked Go grant again: {}",
        outcome(&open(&go_browser, &g5))
    ));
    let file = std::fs::read(n.pen().join("temp-web-revocations.json")).unwrap_or_default();
    let keys: Vec<String> = serde_json::from_slice::<Value>(&file)
        .ok()
        .and_then(|v| v.as_object().map(|o| o.keys().cloned().collect()))
        .unwrap_or_default();
    t.push(format!("temp-web-revocations.json members {keys:?}"));
    t
}

#[test]
fn g2b_temporary_web_grants_are_admitted_listed_revoked_and_replays_refused_as_by_go() {
    let pairs = [(Impl::Go, Impl::Go), (Impl::Rust, Impl::Rust)];
    let all = on_topologies(&pairs, temp_web);
    for (t, (imp, _)) in all.iter().zip(pairs) {
        eprintln!("==== {} node\n{}", imp.label(), t.join("\n"));
    }
    same_as_go_go(&pairs, &all);
}
