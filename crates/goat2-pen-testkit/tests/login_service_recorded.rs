//! The login service answers as Go's `pen/internal/logintest` did. `go_recorded/login_service.json` holds one conversation
//! with Go's service (built at goat2 2b747c0bf5, before `pen/` was retired): the status and body of each answer, refusals
//! included. The same conversation is held here, and each answer must be equal once ids, codes, keys and times that the
//! service draws are masked.

use std::collections::BTreeMap;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::TcpStream;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use goat2_pen_proto::identity::{PenIdentity, encode_b64url};
use goat2_pen_proto::login;
use goat2_pen_testkit::{LoginOptions, LoginService};
use serde_json::{Value, json};

const APPROVE: &str = "sub-1,person@example.test,acct-1";

fn now_ms() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    u64::try_from(since.as_millis()).unwrap()
}

/// One conversation: every answer is noted under its step's name, masked.
struct Talk {
    url: String,
    notes: BTreeMap<String, Value>,
}

impl Talk {
    fn ask(&mut self, step: &str, method: &str, path: &str, body: &Value, headers: &str) -> Value {
        let addr = self.url.strip_prefix("http://").unwrap();
        let mut c = TcpStream::connect(addr).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        let body = body.to_string();
        write!(
            c,
            "{method} {path} HTTP/1.1\r\nHost: {addr}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        // by its length: Go resets a connection whose request body it did not read once it has answered
        let mut r = BufReader::new(c);
        let mut head = String::new();
        while !head.ends_with("\r\n\r\n") {
            assert_ne!(r.read_line(&mut head).unwrap(), 0, "{step}: {head}");
        }
        let head = head.to_ascii_lowercase();
        let status: u16 = head.split(' ').nth(1).unwrap().parse().unwrap();
        let length = head.split("content-length: ").nth(1).unwrap();
        let length: usize = length.split("\r\n").next().unwrap().parse().unwrap();
        let mut text = vec![0; length];
        r.read_exact(&mut text).unwrap();
        let v: Value = serde_json::from_slice(&text).unwrap_or(Value::Null);
        let masked = self.mask(&v);
        let noted = self
            .notes
            .insert(step.to_owned(), json!({ "status": status, "body": masked }));
        assert!(noted.is_none(), "step {step} twice");
        v
    }

    fn post(&mut self, step: &str, path: &str, body: &Value) -> Value {
        self.ask(step, "POST", path, body, "")
    }

    /// Drops what the service draws itself; an assertion is opened, so its claims are compared.
    fn mask(&self, v: &Value) -> Value {
        match v {
            Value::Object(o) => o
                .iter()
                .map(|(k, x)| {
                    let x = match k.as_str() {
                        "assertion" => {
                            let a: login::Assertion = serde_json::from_value(x.clone()).unwrap();
                            self.mask(&serde_json::from_slice(&a.body).unwrap())
                        }
                        "deviceCode" | "userCode" | "kid" | "pub" | "iat" | "exp"
                        | "displacedAtMs" => json!("<drawn>"),
                        "verificationUriComplete" => {
                            let uri = x.as_str().unwrap().replace(&self.url, "<url>");
                            json!(uri.split_once('=').unwrap().0)
                        }
                        _ => self.mask(x),
                    };
                    (k.clone(), x)
                })
                .collect(),
            // only the mesh's members can be several, and Go lists them in map order
            Value::Array(a) => {
                let mut a: Vec<Value> = a.iter().map(|x| self.mask(x)).collect();
                a.sort_by_key(|x| x["nodeId"].to_string());
                a.into()
            }
            Value::String(s) => json!(s.replace(&self.url, "<url>")),
            x => x.clone(),
        }
    }

    /// A sign-in of `id` as `name`: the token answer.
    fn sign_in(&mut self, step: &str, id: &PenIdentity, name: &str, intent: &str) -> Value {
        // An assertion names its second: two sign-ins of one machine in one second would get the same one.
        let second = now_ms() / 1000;
        while now_ms() / 1000 == second {
            // discipline-allow: test-fixed-sleep polls the clock for the next second, nothing is read after it
            std::thread::sleep(Duration::from_millis(20));
        }
        let message = login::start_message(id.sign_pub(), id.noise_pub(), name);
        let mut body = json!({
            "signPub": id.sign_pub_b64(), "noisePub": id.noise_pub_b64(), "name": name, "proof": sig(id, &message),
        });
        if !intent.is_empty() {
            body["intent"] = json!(intent);
        }
        let start = self.post(&format!("{step}: start"), "/v1/device/start", &body);
        let code = start["deviceCode"].as_str().unwrap().to_owned();
        let poll = json!({ "deviceCode": code, "proof": sig(id, &login::poll_message(&code)) });
        let token = self.post(&format!("{step}: token"), "/v1/device/token", &poll);
        self.post(&format!("{step}: token again"), "/v1/device/token", &poll);
        token
    }

    fn register(&mut self, step: &str, id: &PenIdentity, token: &Value, mesh: &str) {
        let a: login::Assertion = serde_json::from_value(token["assertion"].clone()).unwrap();
        let proof = sig(id, &login::register_message(&a.body, mesh));
        let body = json!({ "assertion": a, "meshId": mesh, "proof": proof });
        self.post(step, "/v1/mesh/register", &body);
    }
}

fn sig(id: &PenIdentity, message: &[u8]) -> String {
    encode_b64url(&id.sign_ed25519(message).unwrap())
}

fn id(seed: u8) -> PenIdentity {
    PenIdentity::from_seeds([seed; 32], [seed + 100; 32]).unwrap()
}

fn converse(url: String) -> BTreeMap<String, Value> {
    let mut t = Talk {
        url,
        notes: BTreeMap::new(),
    };
    let (a, b, c, d) = (id(1), id(2), id(3), id(4));
    let get = |t: &mut Talk, step: &str, path: &str| t.ask(step, "GET", path, &Value::Null, "");
    get(&mut t, "keys", "/v1/keys");
    assert_eq!(get(&mut t, "unknown route", "/v1/nope"), Value::Null);

    // device flow refusals
    let start = |id: &PenIdentity, name: &str| {
        json!({
            "signPub": id.sign_pub_b64(), "noisePub": id.noise_pub_b64(), "name": name,
            "proof": sig(id, &login::start_message(id.sign_pub(), id.noise_pub(), name)),
        })
    };
    let changed = |mut v: Value, k: &str, x: Value| {
        v[k] = x;
        v
    };
    let ok = start(&a, "nodea");
    for (step, body) in [
        ("start: not an object", json!([])),
        (
            "start: unknown member",
            changed(ok.clone(), "extra", json!(1)),
        ),
        (
            "start: name of another type",
            changed(ok.clone(), "name", json!(1)),
        ),
        (
            "start: unknown intent",
            changed(ok.clone(), "intent", json!("x")),
        ),
        (
            "start: unknown provider",
            changed(ok.clone(), "provider", json!("apple")),
        ),
        (
            "start: proof of another name",
            changed(ok.clone(), "name", json!("nodeb")),
        ),
        (
            "start: bad key",
            changed(ok.clone(), "signPub", json!("AA")),
        ),
        ("start: bad name", start(&a, "Bad Name")),
        ("start: no proof", changed(ok.clone(), "proof", json!(""))),
        (
            "start: github",
            changed(ok.clone(), "provider", json!("github")),
        ),
        ("start: google", changed(ok, "provider", json!("google"))),
    ] {
        t.post(step, "/v1/device/start", &body);
    }
    let unknown = json!({ "deviceCode": "x", "proof": sig(&a, &login::poll_message("x")) });
    t.post("token: unknown code", "/v1/device/token", &unknown);
    t.post("token: bad request", "/v1/device/token", &json!({ "x": 1 }));

    // the first machine founds the account's mesh
    let ta = t.sign_in("a signs in", &a, "nodea", "");
    t.register("a registers with another's proof", &b, &ta, "mesh-1");
    t.register("a registers", &a, &ta, "mesh-1");
    t.register("a registers again", &a, &ta, "mesh-1");
    t.post(
        "register: bad request",
        "/v1/mesh/register",
        &json!({ "meshId": "m" }),
    );
    let null = json!({ "assertion": null, "meshId": "m", "proof": "" });
    t.post("register: null assertion", "/v1/mesh/register", &null);
    // a second is offered it, and cannot register another
    let tb = t.sign_in("b signs in", &b, "nodeb", "");
    t.register("b registers another mesh", &b, &tb, "mesh-2");
    t.register("b registers", &b, &tb, "mesh-1");

    // vouch
    let vouch = |by: &PenIdentity, who: &PenIdentity, mesh: &str, ts: u64, name: &str| {
        let m = login::vouch_message("acct-1", mesh, who.sign_pub(), who.noise_pub(), ts);
        json!({
            "accountId": "acct-1", "meshId": mesh, "memberSignPub": who.sign_pub_b64(),
            "memberNoisePub": who.noise_pub_b64(), "name": name, "by": by.sign_pub_b64(), "ts": ts,
            "proof": sig(by, &m),
        })
    };
    let path = "/v1/mesh/vouch";
    t.post(
        "vouch: stale",
        path,
        &vouch(&a, &c, "mesh-1", now_ms() - 121_000, "c"),
    );
    t.post(
        "vouch: from the future",
        path,
        &vouch(&a, &c, "mesh-1", now_ms() + 125_000, "c"),
    );
    t.post(
        "vouch: itself",
        path,
        &vouch(&a, &a, "mesh-1", now_ms(), "a"),
    );
    t.post(
        "vouch: bad name",
        path,
        &vouch(&a, &c, "mesh-1", now_ms(), "Bad Name"),
    );
    t.post(
        "vouch: by a stranger",
        path,
        &vouch(&d, &c, "mesh-1", now_ms(), "c"),
    );
    t.post(
        "vouch: another mesh",
        path,
        &vouch(&a, &c, "mesh-9", now_ms(), "c"),
    );
    t.post("vouch", path, &vouch(&a, &c, "mesh-1", now_ms(), ""));
    t.post("vouch again", path, &vouch(&a, &c, "mesh-1", now_ms(), "c"));
    t.post(
        "vouch: by a vouched machine",
        path,
        &vouch(&c, &d, "mesh-1", now_ms(), "d"),
    );

    // forget
    let forget = |by: &PenIdentity, who: &PenIdentity, ts: u64| {
        let m = login::forget_message(&who.node_id(), ts);
        json!({ "nodeId": who.node_id(), "by": by.sign_pub_b64(), "ts": ts, "proof": sig(by, &m) })
    };
    let path = "/v1/mesh/forget";
    t.post("forget: bad request", path, &json!({ "ts": "1" }));
    t.post("forget: stale", path, &forget(&a, &c, now_ms() - 121_000));
    let forged = changed(forget(&a, &c, now_ms()), "by", json!(d.sign_pub_b64()));
    t.post("forget: another's key", path, &forged);
    t.post("forget: by a stranger", path, &forget(&d, &c, now_ms()));
    t.post("forget", path, &forget(&a, &c, now_ms()));
    t.post("forget again", path, &forget(&a, &c, now_ms()));
    t.post(
        "vouch: a forgotten machine",
        "/v1/mesh/vouch",
        &vouch(&a, &c, "mesh-1", now_ms(), "c"),
    );

    // entitlement refresh
    let refresh = |by: &PenIdentity, ts: u64| {
        let m = login::entitlement_refresh_message("acct-1", ts);
        json!({ "accountId": "acct-1", "by": by.sign_pub_b64(), "ts": ts, "proof": sig(by, &m) })
    };
    let path = "/v1/entitlement/refresh";
    let bearer = "Authorization: Bearer x\r\n";
    t.ask(
        "refresh: with a bearer",
        "POST",
        path,
        &refresh(&a, now_ms()),
        bearer,
    );
    t.post("refresh: bad request", path, &json!({}));
    t.post("refresh: stale", path, &refresh(&a, now_ms() - 121_000));
    t.post("refresh: by a stranger", path, &refresh(&d, now_ms()));
    t.post("refresh", path, &refresh(&a, now_ms()));

    // early access: no code and no bearer is known to the service
    let redeem = |by: &PenIdentity, account: &str, code: &str, ts: u64| {
        let m = login::redeem_early_access_message(account, code, ts);
        json!({ "code": code, "accountId": account, "by": by.sign_pub_b64(), "ts": ts, "proof": sig(by, &m) })
    };
    let path = "/v1/early-access/redeem";
    let good = "GOAT-AB12-CD34";
    t.post("redeem: bad request", path, &json!({ "code": 1 }));
    for (step, code) in [
        ("redeem: short code", "GOAT-AB12-CD3"),
        ("redeem: another prefix", "BOAT-AB12-CD34"),
        ("redeem: a sign in the code", "GOAT-AB1!-CD34"),
        ("redeem: groups of another size", "GOAT-AB1-CD345"),
    ] {
        t.post(step, path, &redeem(&a, "acct-1", code, now_ms()));
    }
    let known = redeem(&a, "acct-1", good, now_ms());
    t.ask("redeem: unknown bearer", "POST", path, &known, bearer);
    let basic = "Authorization: Basic x\r\n";
    t.ask("redeem: another scheme", "POST", path, &known, basic);
    t.post("redeem: nobody", path, &json!({ "code": good }));
    t.post(
        "redeem: stale",
        path,
        &redeem(&a, "acct-1", good, now_ms() - 121_000),
    );
    t.post(
        "redeem: another's key",
        path,
        &changed(known, "by", json!(b.sign_pub_b64())),
    );
    t.post(
        "redeem: by a stranger",
        path,
        &redeem(&d, "acct-1", good, now_ms()),
    );
    t.post(
        "redeem: for another account",
        path,
        &redeem(&a, "acct-2", good, now_ms()),
    );
    t.post(
        "redeem",
        path,
        &redeem(&a, "acct-1", " goat-ab12-cd34 ", now_ms()),
    );
    let path = "/v1/early-access/status";
    t.ask("early access: no bearer", "GET", path, &Value::Null, "");
    t.ask(
        "early access: another scheme",
        "GET",
        path,
        &Value::Null,
        basic,
    );
    t.ask(
        "early access: unknown bearer",
        "GET",
        path,
        &Value::Null,
        bearer,
    );

    // apple
    let apple = |token: &str, signer: &PenIdentity| {
        let m = login::apple_signin_message(a.sign_pub(), a.noise_pub(), "nodea", token, "");
        json!({
            "signPub": a.sign_pub_b64(), "noisePub": a.noise_pub_b64(), "name": "nodea",
            "identityToken": token, "proof": sig(signer, &m),
        })
    };
    let path = "/v1/apple/signin";
    t.post("apple: no token", path, &apple("", &a));
    t.post("apple: another's proof", path, &apple("tok", &b));
    t.post("apple: unknown token", path, &apple("tok", &a));

    // fleet reset by a machine that is not in the fleet
    let td = t.sign_in("d signs in", &d, "noded", "");
    let tr = t.sign_in("d signs in to reset", &d, "noded", "fleet_reset");
    t.register("a reset sign-in registers", &d, &tr, "mesh-1");
    let reset = |token: &Value, old: &str, new: &str, ts: u64, recovery: &str| {
        let a: login::Assertion = serde_json::from_value(token["assertion"].clone()).unwrap();
        let m = login::fleet_reset_message(&a.body, "acct-1", old, new, ts);
        json!({
            "assertion": a, "oldMeshId": old, "newMeshId": new, "name": "noded", "ts": ts, "proof": sig(&d, &m),
            "confirmPhrase": "RESET FLEET", "recoveryCode": recovery,
        })
    };
    let path = "/v1/account/fleet/reset";
    let good = |ts: u64| reset(&tr, "mesh-1", "mesh-3", ts, "code-1");
    let phrase = changed(good(now_ms()), "confirmPhrase", json!("reset"));
    t.post("reset: another phrase", path, &phrase);
    t.post(
        "reset: same mesh",
        path,
        &reset(&tr, "mesh-1", "mesh-1", now_ms(), "code-1"),
    );
    t.post("reset: stale", path, &good(now_ms() - 121_000));
    let moved = changed(good(now_ms()), "newMeshId", json!("mesh-4"));
    t.post("reset: another mesh than proven", path, &moved);
    t.post(
        "reset: ordinary sign-in",
        path,
        &reset(&td, "mesh-1", "mesh-3", now_ms(), "code-1"),
    );
    t.post(
        "reset: no recovery code",
        path,
        &reset(&tr, "mesh-1", "mesh-3", now_ms(), ""),
    );
    t.post(
        "reset: wrong recovery code",
        path,
        &reset(&tr, "mesh-1", "mesh-3", now_ms(), "x"),
    );
    t.post(
        "reset: another old mesh",
        path,
        &reset(&tr, "mesh-0", "mesh-3", now_ms(), "code-1"),
    );
    t.post("reset: the lost answer", path, &good(now_ms()));
    t.post(
        "reset again",
        path,
        &reset(&tr, "mesh-3", "mesh-5", now_ms(), "code-1"),
    );
    t.post(
        "refresh: displaced",
        "/v1/entitlement/refresh",
        &refresh(&a, now_ms()),
    );
    let tr = t.sign_in("d signs in to reset again", &d, "noded", "fleet_reset");
    t.post(
        "a second reset",
        path,
        &reset(&tr, "mesh-3", "mesh-5", now_ms(), "code-1"),
    );

    // account deletion
    let delete = |by: &PenIdentity, ts: u64| {
        let m = login::delete_account_message("acct-1", ts);
        json!({ "accountId": "acct-1", "by": by.sign_pub_b64(), "ts": ts, "proof": sig(by, &m) })
    };
    let mut del = |step: &str, body: &Value| t.ask(step, "DELETE", "/v1/account", body, "");
    del("delete: bad request", &json!({}));
    del("delete: stale", &delete(&d, now_ms() - 121_000));
    del("delete: by a displaced machine", &delete(&a, now_ms()));
    del("delete", &delete(&d, now_ms()));
    del("delete again", &delete(&d, now_ms()));
    t.notes
}

#[test]
fn the_service_answers_as_go_did() {
    let service = LoginService::start(LoginOptions {
        approve: Some(APPROVE.into()),
        fleet_reset: true,
        recovery_code: "code-1".into(),
        lose_first_reset_answer: true,
        ..LoginOptions::default()
    });
    let got = converse(std::env::var("PEN4C2_GO_URL").unwrap_or(service.url.clone()));
    if let Some(out) = std::env::var_os("PEN4C2_RECORD") {
        std::fs::write(out, serde_json::to_string_pretty(&got).unwrap() + "\n").unwrap();
        return;
    }
    let want: BTreeMap<String, Value> =
        serde_json::from_str(include_str!("go_recorded/login_service.json")).unwrap();
    let steps = |m: &BTreeMap<String, Value>| m.keys().cloned().collect::<Vec<_>>();
    assert_eq!(steps(&got), steps(&want), "the same conversation");
    for (step, answer) in &want {
        assert_eq!(&got[step], answer, "{step}");
    }
}

/// Without an account to approve, a sign-in stays pending, and a poll within two seconds is told to slow down.
#[test]
fn an_unapproved_sign_in_stays_pending() {
    let service = LoginService::start(LoginOptions::default());
    let mut t = Talk {
        url: service.url.clone(),
        notes: BTreeMap::new(),
    };
    t.sign_in("a", &id(1), "nodea", "");
    assert_eq!(
        t.notes["a: token"],
        json!({ "status": 428, "body": { "status": "pending" } })
    );
    assert_eq!(
        t.notes["a: token again"],
        json!({ "status": 429, "body": { "status": "slow_down" } })
    );
}
