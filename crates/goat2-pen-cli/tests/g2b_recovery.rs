//! Gate G2b, account recovery (issue #7089): a new computer that joins, is denied, asks what became of its request, is
//! invited, or makes its own mesh the account's fleet. Every scenario runs through the control socket of real daemons of
//! both implementations in every pairing, against the Go login service as a process; what each daemon answers (ids, keys,
//! times and codes replaced) must equal the Go-Go run.
#![cfg(unix)]

mod g2_support;

use g2_support::account::*;
use g2_support::*;
use serde_json::{Value, json};

const ACCOUNT: &str = "g2b-sub,g2b@example.test,acct_g2b";
const MINUTE: i64 = 60 * 1000;

fn now_ms() -> i64 {
    let d = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    i64::try_from(d.as_millis()).unwrap()
}

/// `v` with the members that differ between two runs shown only as present.
fn steady(v: &Value) -> Value {
    const VOLATILE: [&str; 13] = [
        "expiresAt",
        "deniedUntilMs",
        "displacedAtMs",
        "qrRequestId",
        "qrChallenge",
        "qrExpiresAt",
        "qrVerifyCode",
        "qrPubKeyHash",
        "deviceCode",
        "userCode",
        "verificationUri",
        "meshVouch",
        "at",
    ];
    match v {
        Value::Object(o) => Value::Object(
            o.iter()
                .filter(|(k, _)| *k != "uplink" && *k != "acctGen")
                .map(|(k, x)| {
                    let shown = VOLATILE.contains(&k.as_str());
                    (
                        k.clone(),
                        if shown { json!("<present>") } else { steady(x) },
                    )
                })
                .collect(),
        ),
        Value::Array(a) => Value::Array(a.iter().map(steady).collect()),
        x => x.clone(),
    }
}

struct Run {
    relay: Relay,
    svc: LoginService,
    m: Masker,
    t: Vec<String>,
}

impl Run {
    fn new(flags: &[&str]) -> Run {
        let (relay, svc) = (Relay::start(), LoginService::start_with(ACCOUNT, flags));
        let mut m = Masker::new();
        m.add(&svc.url, "<LOGIN>");
        m.add(&relay.url, "<RELAY>");
        Run {
            relay,
            svc,
            m,
            t: Vec::new(),
        }
    }

    fn node(&mut self, imp: Impl, name: &str, label: &str) -> Node {
        let mut n = Node::new(imp, name);
        n.set_env("GOAT2_PEN_LOGIN", &self.svc.url);
        n.up(&["--relay", &self.relay.url]);
        self.m.node(&n, label);
        let s = n.op(&json!({"op": "status"}));
        let mesh = s["meshId"].as_str().unwrap_or_default();
        self.m.add(mesh, &format!("<{label}-MESH>"));
        n
    }

    fn say(&mut self, what: &str, v: &Value) {
        let line = self.m.json(what, &steady(v));
        self.t.push(line);
    }

    /// Starts a device sign-in on `n`; the service approves it at once.
    fn begin(&mut self, n: &Node, what: &str, intent: Option<&str>) -> Value {
        let mut req =
            json!({"op": "account.login", "provider": "google", "loginUrl": self.svc.url});
        if let Some(i) = intent {
            req["intent"] = json!(i);
        }
        let v = n.op(&req);
        self.say(what, &v);
        json!({"provider": "google", "loginUrl": self.svc.url, "deviceCode": v["deviceCode"], "interval": 1, "expiresIn": 60})
    }

    /// A whole sign-in of `n` through the host's two ops.
    fn sign_in(&mut self, n: &Node, what: &str) -> Value {
        let mut req = self.begin(n, &format!("{what}: start"), None);
        req["op"] = json!("account.login.complete");
        let v = n.op(&req);
        self.say(what, &v);
        v
    }
}

fn status(n: &Node) -> Value {
    n.op(&json!({"op": "account.status"}))
}

fn join_state(v: &Value) -> &str {
    v["meshJoin"]["state"].as_str().unwrap_or_default()
}

fn wait_join(n: &Node, state: &str) -> Value {
    wait_op(n, &json!({"op": "account.status"}), state, |v| {
        join_state(v) == state
    })
}

/// The minutes the one denial on `n` still runs, rounded up.
fn denied_minutes(v: &Value) -> i64 {
    let until = v["denied"][0]["deniedUntilMs"].as_i64().unwrap_or_default();
    (until - now_ms() + MINUTE - 1).div_euclid(MINUTE)
}

/// A denial reaches the waiting machine, lasts longer the second time, is listed without a key and can be cleared.
fn denials(ia: Impl, ib: Impl) -> Vec<String> {
    let mut r = Run::new(&["--fleet-reset"]);
    let a = r.node(ia, "nodea", "A");
    let b = r.node(ib, "nodeb", "B");
    r.sign_in(&a, "a signs in");
    let locked = a.cli(&["lock", "on"]);
    assert!(locked.status.success(), "{}", text(&locked));
    let (deny, list) = (
        json!({"op": "account.deny"}),
        json!({"op": "account.denied"}),
    );
    let fp = goat2_pen_proto::identity::fingerprint(
        &goat2_pen_proto::identity::decode_key_32(&b.noise_pub()).unwrap(),
    );
    let with = |op: &Value, subject: &str| {
        let mut v = op.clone();
        v["subject"] = json!(subject);
        v
    };
    r.sign_in(&b, "b signs in");
    assert_eq!(join_state(&status(&b)), "pending_approval");
    let v = a.op(&with(&deny, &fp));
    r.say("a denies b", &v);
    let v = a.op(&list);
    assert_eq!(denied_minutes(&v), 15, "{v}");
    r.say("a's denials", &v);
    // b asks a what became of its request: the member answers, whichever program either of them runs
    let v = wait_join(&b, "refused");
    assert_eq!(v["meshJoin"]["refusalCode"], "denied_by_member", "{v}");
    let until = v["meshJoin"]["deniedUntilMs"].as_i64().unwrap_or_default();
    assert_eq!(
        Some(until),
        a.op(&list)["denied"][0]["deniedUntilMs"].as_i64()
    );
    r.say("b learns it", &v);
    // while it lasts, a sign-in is refused at once with the same end
    r.sign_in(&b, "b signs in while denied");
    for op in ["account.denied", "account.undeny"] {
        let v = a.op(&json!({"op": op, "subject": fp, "caller": "remote"}));
        r.say(&format!("a remote {op}"), &v);
    }
    let undeny = json!({"op": "account.undeny"});
    for subject in ["zz", "0000 0000", fp.as_str(), fp.as_str()] {
        let v = a.op(&with(&undeny, subject));
        r.say("a clears a denial", &v);
    }
    let v = a.op(&list);
    r.say("a's denials after", &v);
    r.sign_in(&b, "b signs in again");
    let v = a.op(&json!({"op": "account.approve", "subject": fp}));
    assert!(v.get("error").is_none(), "{v}");
    let v = wait_join(&b, "joined");
    r.say("b joined", &v);
    r.t
}

/// An invite to the account's mesh finishes the sign-in that waits; without one the person is asked to sign in.
fn invites(ia: Impl, ib: Impl) -> Vec<String> {
    let mut r = Run::new(&[]);
    let a = r.node(ia, "nodea", "A");
    let b = r.node(ib, "nodeb", "B");
    let c = r.node(ib, "nodec", "C");
    r.sign_in(&a, "a signs in");
    assert!(a.cli(&["lock", "on"]).status.success());
    r.sign_in(&b, "b signs in");
    assert_eq!(join_state(&status(&b)), "pending_approval");
    for (n, name, asked) in [(&b, "nodeb", false), (&c, "nodec", true)] {
        let v = n.op(&json!({"op": "join", "token": a.invite(), "name": name}));
        assert_eq!(v.get("requiresPostJoinSignIn").is_some(), asked, "{v}");
        r.t.push(format!("{name} asked: {}", v["requiresPostJoinSignIn"]));
        let v = status(n);
        assert_eq!(v["signedIn"], json!(!asked), "{v}");
        r.say(&format!("{name} after the invite"), &v);
    }
    r.t
}

/// A new machine makes its mesh the account's fleet: its sign-in does nothing else, the recovery code is asked for without
/// a new one, and the old machine learns who displaced it.
fn reset(ia: Impl, ib: Impl) -> Vec<String> {
    let mut r = Run::new(&["--fleet-reset", "--recovery-code", "right"]);
    let mut a = r.node(ia, "nodea", "A");
    let b = r.node(ib, "nodeb", "B");
    r.sign_in(&a, "a signs in");
    let mut done = r.begin(&b, "b starts a reset", Some("fleet_reset"));
    let v = b.op(&json!({"op": "account.login", "loginUrl": r.svc.url, "intent": "fleet_reset", "wait": true}));
    r.say("a reset cannot be waited for", &v);
    let v = b.op(&json!({"op": "account.login", "loginUrl": r.svc.url, "intent": "else"}));
    r.say("an unknown intent", &v);
    done["op"] = json!("account.login.complete");
    let v = b.op(&done);
    r.say("a reset sign-in does not sign in", &v);
    done["op"] = json!("account.fleet.reset.complete");
    let steps = [
        (
            "a remote caller",
            json!({"caller": "remote", "confirmPhrase": "RESET FLEET"}),
        ),
        (
            "another phrase",
            json!({"caller": "local", "confirmPhrase": "reset fleet"}),
        ),
        (
            "no code",
            json!({"caller": "local", "confirmPhrase": "RESET FLEET"}),
        ),
        ("a wrong code", json!({"recoveryCode": "wrong"})),
        ("the code", json!({"recoveryCode": "right"})),
        ("the same request again", json!({})),
    ];
    for (what, more) in steps {
        for (k, x) in more.as_object().unwrap() {
            done[k] = x.clone();
        }
        let v = b.op(&done);
        r.say(what, &v);
    }
    let v = status(&b);
    assert_eq!(
        (&v["signedIn"], &v["bound"]),
        (&json!(true), &json!(true)),
        "{v}"
    );
    let plain = r.begin(&b, "an ordinary start", None);
    done["deviceCode"] = plain["deviceCode"].clone();
    let v = b.op(&done);
    r.say("an ordinary sign-in resets nothing", &v);
    // a restart makes the old machine refresh, and the service says who took the account
    a.down();
    let url = r.relay.url.clone();
    a.up(&["--relay", &url]);
    let v = wait_op(&a, &json!({"op": "account.status"}), "displaced", |v| {
        !v["fleetResetDisplaced"].is_null()
    });
    assert_eq!(v["fleetResetDisplaced"]["actorNodeName"], "nodeb", "{v}");
    r.say("a was displaced", &v["fleetResetDisplaced"]);
    r.t
}

/// The service acts on the reset and its answer is lost: a new reset sign-in finishes, and nobody is displaced twice.
fn lost_answer(_: Impl, ib: Impl) -> Vec<String> {
    let mut r = Run::new(&["--fleet-reset", "--lose-first-reset-answer"]);
    let a = r.node(Impl::Go, "nodea", "A");
    let b = r.node(ib, "nodeb", "B");
    r.sign_in(&a, "a signs in");
    for what in ["the answer is lost", "a new reset sign-in finishes"] {
        let mut done = r.begin(&b, "b starts a reset", Some("fleet_reset"));
        done["op"] = json!("account.fleet.reset.complete");
        done["confirmPhrase"] = json!("RESET FLEET");
        let v = b.op(&done);
        r.say(what, &v);
    }
    assert_eq!(status(&b)["bound"], json!(true));
    r.t
}

/// A sign-out while the service answers wins over the answer; the next ordinary sign-in binds.
fn signed_out_meanwhile(_: Impl, ib: Impl) -> Vec<String> {
    let gate = tempfile::Builder::new()
        .prefix("g2b-gate-")
        .tempdir_in("/tmp")
        .unwrap();
    let dir = gate.path().to_str().unwrap();
    let mut r = Run::new(&["--fleet-reset", "--reset-gate", dir]);
    let a = r.node(Impl::Go, "nodea", "A");
    let b = r.node(ib, "nodeb", "B");
    r.sign_in(&a, "a signs in");
    let mut done = r.begin(&b, "b starts a reset", Some("fleet_reset"));
    done["op"] = json!("account.fleet.reset.complete");
    done["confirmPhrase"] = json!("RESET FLEET");
    let left = std::thread::scope(|s| {
        let asked = s.spawn(|| b.op(&done));
        let deadline = std::time::Instant::now() + WAIT;
        while !gate.path().join("asked").exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "the service was not asked"
            );
            // discipline-allow: test-fixed-sleep bounded poll of a file, never a sleep then read
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let leave = b.op(&json!({"op": "leave"}));
        let out = b.op(&json!({"op": "account.logout"}));
        assert_eq!(out["signedOut"], true, "{out}");
        std::fs::write(gate.path().join("go"), "").unwrap();
        let v = asked.join().unwrap();
        assert!(v.get("error").is_some(), "the reset went on: {v}");
        leave
    });
    r.say("no leave during a reset", &left);
    let v = status(&b);
    r.say("after the sign-out", &v);
    assert_eq!(
        (&v["signedIn"], &v["bound"]),
        (&json!(false), &json!(false))
    );
    r.sign_in(&b, "an ordinary sign-in binds");
    assert_eq!(status(&b)["bound"], json!(true));
    r.t
}

#[track_caller]
fn compare(pairs: &[(Impl, Impl)], f: fn(Impl, Impl) -> Vec<String>) {
    let all = on_topologies(pairs, f);
    eprintln!(
        "==== go-go
{}",
        all[0].join(
            "
"
        )
    );
    same_as_go_go(pairs, &all);
}

const EACH: [(Impl, Impl); 2] = [(Impl::Go, Impl::Go), (Impl::Go, Impl::Rust)];

#[test]
fn g2b_a_denial_reaches_the_machine_and_can_be_cleared() {
    compare(&TOPOLOGIES, denials);
}

#[test]
fn g2b_an_invite_finishes_the_waiting_sign_in() {
    compare(&TOPOLOGIES, invites);
}

#[test]
fn g2b_a_fleet_reset_moves_the_account() {
    compare(&TOPOLOGIES, reset);
}

#[test]
fn g2b_a_lost_reset_answer_is_finished_by_a_new_reset() {
    compare(&EACH, lost_answer);
}

#[test]
fn g2b_a_sign_out_during_a_reset_is_not_undone() {
    compare(&EACH, signed_out_meanwhile);
}
