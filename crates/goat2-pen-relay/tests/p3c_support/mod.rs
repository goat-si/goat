//! The Rust side of the P3-C Go parity test: answers each case the way `p3c_oracle/oracle_test.go` answers it with
//! the Go relay, using the Rust policy and accounting components. Shared by `p3c_go_parity.rs`.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use ed25519_dalek::SigningKey;
use goat2_pen_relay::Clock;
use goat2_pen_relay::accounting::meter::Charge;
use goat2_pen_relay::accounting::traffic::TrafficOptions;
use goat2_pen_relay::accounting::{
    EntitlementCounters, Meter, MeterBook, Quota, QuotaBook, RoomBilling, SessionEnd, SessionTally,
    Traffic,
};
use goat2_pen_relay::hooks::Role;
use goat2_pen_relay::policy::admission::UplinkRefusal;
use goat2_pen_relay::policy::entitlement::{Entitlement, sign_entitlement};
use goat2_pen_relay::policy::gojson::{self, Raw};
use goat2_pen_relay::policy::gotime::GoTime;
use goat2_pen_relay::policy::jwt::{
    Ed25519JwtVerifier, HmacJwtVerifier, JwtClaims, JwtVerifier,
    extract_revocation_control_bearer_token, sign_ed25519_jwt, sign_hmac_jwt,
};
use goat2_pen_relay::policy::revocation::RevocationEvent;
use goat2_pen_relay::policy::ws_ticket::{has_forbidden_auth_query, parse_tunnel_subprotocols};
use goat2_pen_relay::policy::{
    EntitlementVerifier, NoSockets, Policy, PolicyConfig, PolicyHandles, Token,
    proxy::client_source_key,
};
use goat2_pen_relay::service::{Body, Peer};
use http_body_util::{BodyExt as _, Full};
use hyper::header::{HeaderMap, HeaderName, HeaderValue};
use hyper::{Request, Response};
use serde_json::{Value, json};

/// 2026-01-01T00:00:00Z.
pub const NOW: i64 = 1_767_225_600;

pub fn seed(b: u8) -> [u8; 32] {
    [b; 32]
}

pub fn public(b: u8) -> Vec<u8> {
    SigningKey::from_bytes(&seed(b))
        .verifying_key()
        .to_bytes()
        .to_vec()
}

/// A clock tests move by hand.
pub struct TestClock(Mutex<SystemTime>);

impl TestClock {
    pub fn at(secs: i64) -> Arc<Self> {
        Arc::new(TestClock(Mutex::new(
            UNIX_EPOCH + Duration::from_secs(secs as u64),
        )))
    }

    pub fn advance(&self, secs: i64) {
        let mut t = self.0.lock().unwrap();
        *t = if secs >= 0 {
            *t + Duration::from_secs(secs as u64)
        } else {
            *t - Duration::from_secs(secs.unsigned_abs())
        };
    }
}

impl Clock for TestClock {
    fn now(&self) -> SystemTime {
        *self.0.lock().unwrap()
    }
}

/// A shared log buffer.
#[derive(Clone, Default)]
pub struct Sink(Arc<Mutex<Vec<u8>>>);

impl Write for Sink {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn s(v: &Value, k: &str) -> String {
    v.get(k)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn i(v: &Value, k: &str) -> i64 {
    v.get(k).and_then(Value::as_i64).unwrap_or_default()
}

fn f(v: &Value, k: &str) -> f64 {
    v.get(k).and_then(Value::as_f64).unwrap_or_default()
}

fn b(v: &Value, k: &str) -> bool {
    v.get(k).and_then(Value::as_bool).unwrap_or_default()
}

fn secs(n: i64) -> Duration {
    Duration::from_secs(n.max(0) as u64)
}

fn headers(v: &Value, sub: &dyn Fn(&str) -> String) -> HeaderMap {
    let mut h = HeaderMap::new();
    for pair in v.as_array().into_iter().flatten() {
        let name = HeaderName::from_bytes(pair[0].as_str().unwrap().as_bytes()).unwrap();
        let value = HeaderValue::from_str(&sub(pair[1].as_str().unwrap())).unwrap();
        h.append(name, value);
    }
    h
}

fn ent_json(e: Option<&Entitlement>) -> Value {
    match e {
        None => Value::Null,
        Some(e) => json!({
            "json": String::from_utf8(gojson::marshal(&e.to_json().unwrap())).unwrap(),
            "kid": e.key_id,
        }),
    }
}

struct Server {
    clock: Arc<TestClock>,
    policy: Policy,
    verifier: Option<Arc<EntitlementVerifier>>,
    counters: Arc<EntitlementCounters>,
    meter: MeterBook,
    quota: QuotaBook,
    traffic: Arc<Traffic>,
    log: Sink,
    traffic_on: bool,
    started: bool,
    traffic_nodes: HashSet<String>,
    origin: String,
}

fn server(c: &Value) -> Server {
    let clock = TestClock::at(i(c, "now"));
    let verifier = c.get("ent").filter(|v| !v.is_null()).map(|v| {
        Arc::new(EntitlementVerifier {
            keys: HashMap::from([
                ("k1".to_string(), public(1)),
                ("k2".to_string(), public(2)),
                ("short".to_string(), vec![1, 2, 3]),
            ]),
            issuer: s(v, "issuer"),
            expected_audience: s(v, "aud"),
            expected_room: s(v, "room"),
            skew: secs(i(v, "skewSecs")),
            now: Some(clock.clone() as Arc<dyn Clock>),
            max_revocations: i(v, "maxRev") as usize,
            ..EntitlementVerifier::default()
        })
    });
    let config = PolicyConfig {
        require_entitlement: b(c, "requireEnt"),
        ws_ticket_allowed_origins: c
            .get("origins")
            .and_then(Value::as_array)
            .map(|a| a.iter().map(|o| o.as_str().unwrap().to_owned()).collect())
            .unwrap_or_default(),
        require_browser_workspace_claim: b(c, "browserWs"),
        ws_ticket_ttl: secs(i(c, "ticketTTLSecs")),
        max_ws_tickets: i(c, "maxTickets") as usize,
        max_ws_tickets_per_account: i(c, "maxTicketsPerAcct") as usize,
        ws_ticket_rate_per_ip: f(c, "ticketRate"),
        ws_ticket_burst_per_ip: f(c, "ticketBurst"),
        revocation_admin_token: Token::new(s(c, "admin")),
        revocation_stream_token: Token::new(s(c, "stream")),
        max_revocations: i(c, "maxRevocations") as usize,
        revocation_ttl: secs(i(c, "revocationTTLSecs")),
        max_owner_slots: i(c, "maxOwnerSlots") as usize,
        trust_proxy_cidrs: c
            .get("trust")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .map(|p| p.as_str().unwrap().parse().unwrap())
                    .collect()
            })
            .unwrap_or_default(),
        trust_cf_connecting_ip: b(c, "trustCF"),
        ..PolicyConfig::default()
    };
    let policy = Policy::new(
        config,
        b(c, "tunnel"),
        clock.clone(),
        PolicyHandles {
            entitlements: verifier.clone(),
            ..PolicyHandles::default()
        },
    );
    let m = c.get("meter").cloned().unwrap_or(Value::Null);
    let meter = Meter {
        cap: m.get("Cap").and_then(Value::as_u64).unwrap_or_default(),
        control_rate: f(&m, "ControlRate"),
        control_burst: f(&m, "ControlBurst"),
    };
    let q = c.get("quota").cloned().unwrap_or(Value::Null);
    let quota = Quota {
        bytes_per_sec: f(&q, "BytesPerSec"),
        burst_bytes: f(&q, "BurstBytes"),
        frames_per_sec: f(&q, "FramesPerSec"),
        burst_frames: f(&q, "BurstFrames"),
        sessions_per_sec: f(&q, "SessionsPerSec"),
        burst_sessions: f(&q, "BurstSessions"),
    };
    let max_accounts = i(c, "maxAccounts") as usize;
    let traffic_nodes: HashSet<String> = c
        .get("trafficNodes")
        .and_then(Value::as_array)
        .map(|a| a.iter().map(|n| n.as_str().unwrap().to_owned()).collect())
        .unwrap_or_default();
    let opts = TrafficOptions {
        burst: f(c, "lineBurst"),
        rate: f(c, "lineRate"),
        queue: 0,
    };
    let origin = match s(c, "origin") {
        o if o.is_empty() => "ws://relay.test".to_owned(),
        o => o,
    };
    Server {
        meter: MeterBook::new(meter, clock.clone(), max_accounts),
        quota: QuotaBook::new(quota, None, clock.clone(), max_accounts),
        traffic: Traffic::with_options(clock.clone(), opts),
        traffic_on: !traffic_nodes.is_empty() || f(c, "lineBurst") > 0.0,
        started: false,
        log: Sink::default(),
        counters: Arc::new(EntitlementCounters::default()),
        traffic_nodes,
        clock,
        policy,
        verifier,
        origin,
    }
}

impl Server {
    fn now(&self) -> GoTime {
        GoTime::from_system(self.clock.now())
    }

    /// Go's `trafficStart`.
    fn traffic_start(&mut self) {
        if !self.traffic_on || self.started {
            return;
        }
        self.started = true;
        let observe = self.verifier.as_ref().map(|_| {
            let c = self.counters.clone();
            Box::new(move || c.snapshot()) as Box<dyn Fn() -> _ + Send + Sync>
        });
        self.traffic
            .start(Box::new(self.log.clone()), observe, None);
    }
}

const HEADER_NAMES: &[&str] = &[
    "content-type",
    "cache-control",
    "x-content-type-options",
    "vary",
    "access-control-allow-origin",
    "access-control-allow-methods",
    "access-control-allow-headers",
    "access-control-max-age",
    "allow",
    "retry-after",
];

async fn answer(
    resp: Response<Body>,
    first_frame_only: bool,
    mask: &[(String, &str)],
) -> (Value, String) {
    let status = resp.status().as_u16();
    let mut hs = serde_json::Map::new();
    for n in HEADER_NAMES {
        let vals: Vec<&str> = resp
            .headers()
            .get_all(*n)
            .iter()
            .map(|v| v.to_str().unwrap())
            .collect();
        if !vals.is_empty() {
            hs.insert((*n).to_owned(), Value::String(vals.join(",")));
        }
    }
    let mut body = resp.into_body();
    let bytes = if first_frame_only && status == 200 {
        // The catch-up: every chunk up to and including the "synced" marker (Go's first flush).
        let mut acc = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while let Some(Ok(f)) = tokio::time::timeout_at(deadline, body.frame())
            .await
            .expect("the stream's catch-up never reached its synced marker")
        {
            acc.extend_from_slice(&f.into_data().unwrap_or_default());
            let text = String::from_utf8_lossy(&acc);
            if text.contains(r#""type":"synced""#) {
                break;
            }
        }
        Bytes::from(acc)
    } else {
        body.collect().await.unwrap().to_bytes()
    };
    let mut text = String::from_utf8(bytes.to_vec()).unwrap();
    let mut ticket = String::new();
    if let Ok(v) = serde_json::from_str::<Value>(&text)
        && let Some(t) = v.get("ticket").and_then(Value::as_str)
        && status == 200
    {
        ticket = t.to_owned();
        text = text.replacen(t, "TICKET", 1);
    }
    for (from, to) in mask {
        text = text.replace(from.as_str(), to);
    }
    (
        json!({"status": status, "headers": hs, "body": text}),
        ticket,
    )
}

fn request(st: &Value, sub: &dyn Fn(&str) -> String) -> Request<Full<Bytes>> {
    let mut r = Request::builder()
        .method(s(st, "method").as_str())
        .uri(format!("http://relay.test{}", sub(&s(st, "target"))))
        .body(Full::new(Bytes::from(s(st, "body"))))
        .unwrap();
    *r.headers_mut() = headers(&st["headers"], sub);
    r
}

fn role(r: &str) -> Role {
    match r {
        "node" => Role::Node,
        "tunnel" => Role::Tunnel,
        _ => Role::Client,
    }
}

fn opt_ent(v: &Value) -> Option<Entitlement> {
    (!v.is_null()).then(|| Entitlement::decode(v.to_string().as_bytes()).unwrap())
}

fn time_of(n: i64) -> GoTime {
    if n == 0 {
        GoTime::ZERO
    } else {
        GoTime::unix(n, 0)
    }
}

async fn steps(c: &Value) -> Value {
    let mut sv = server(&c["server"]);
    let mut rooms: HashMap<i64, RoomBilling> = HashMap::new();
    let mut socks: HashMap<String, (bool, bool)> = HashMap::new();
    let mut ticket = String::new();
    let mut out = Vec::new();
    for st in c["steps"].as_array().unwrap() {
        let epoch = sv.policy.revocations().store().epoch().to_owned();
        let tk = ticket.clone();
        let ep = epoch.clone();
        let sub = move |v: &str| v.replace("$TICKET", &tk).replace("$EPOCH", &ep);
        let mask = vec![(epoch.clone(), "EPOCH")];
        let op = s(st, "op");
        let room_id = i(st, "room");
        let v = match op.as_str() {
            "push" | "claim" | "transfer" | "get" | "ticket" | "observe" | "stream" => {
                let req = request(st, &sub);
                let p = &sv.policy;
                let resp = match op.as_str() {
                    "push" => p.handle_revocation_push(req, &NoSockets).await,
                    "claim" => p.handle_owner_slot_claim(req, &NoSockets).await,
                    "transfer" => p.handle_owner_slot_transfer(req, &NoSockets).await,
                    "get" => p.handle_owner_slot_get(&req),
                    "observe" => sv.counters.handle(p, &req),
                    "stream" => p.handle_revocation_stream(&req),
                    _ => {
                        let remote = match s(st, "remote") {
                            r if r.is_empty() => "192.0.2.1:1234".to_owned(),
                            r => r,
                        };
                        let peer = Peer {
                            remote: remote.parse::<SocketAddr>().unwrap(),
                            tls: false,
                        };
                        p.handle_ws_ticket(req, peer, &sv.origin).await
                    }
                };
                let (v, t) = answer(resp, op == "stream", &mask).await;
                if !t.is_empty() {
                    ticket = t;
                }
                v
            }
            "advance" => {
                sv.clock.advance(i(st, "secs"));
                Value::Null
            }
            "consume" | "admit_client" => {
                let h = headers(&st["headers"], &sub);
                let q = s(st, "query");
                let (res, pen) = if op == "consume" {
                    let a = sv.policy.verify_client_or_tunnel_auth(
                        &h,
                        Some(q.as_str()),
                        role(&s(st, "role")),
                        &s(st, "nodeId"),
                        &sv.origin,
                    );
                    (a.result, a.offered_pen_v2)
                } else {
                    (sv.policy.verify_client_entitlement(&h, &sv.origin), false)
                };
                match res {
                    Ok(e) => json!([ent_json(e.as_ref()), 0, "", pen]),
                    Err(r) => json!([null, r.code, r.reason, pen]),
                }
            }
            "admit_uplink" => {
                let h = headers(&st["headers"], &sub);
                match sv
                    .policy
                    .verify_uplink_entitlement(&h, &sv.origin, &s(st, "nodeId"))
                {
                    Ok(e) => json!([ent_json(e.as_ref()), 0, 0, ""]),
                    Err(UplinkRefusal::Http { status, reason }) => json!([null, status, 0, reason]),
                    Err(UplinkRefusal::Close(r)) => json!([null, 0, r.code, r.reason]),
                }
            }
            "revoke" => {
                let ev = RevocationEvent::decode(s(st, "body").as_bytes()).unwrap_or_default();
                match sv.policy.revoke_jwt(ev, &NoSockets) {
                    Ok((_, k)) => json!([k, ""]),
                    Err(f) => json!([f.kicked, f.error.to_string()]),
                }
            }
            "ent_revoke" => {
                let (value, at, until) = (
                    s(st, "value"),
                    time_of(i(st, "at")),
                    time_of(i(st, "until")),
                );
                match s(st, "role").as_str() {
                    "jti" => sv.policy.revoke_entitlement(&value, until, &NoSockets),
                    "account" => sv
                        .policy
                        .revoke_account_entitlements_before(&value, at, until, &NoSockets),
                    _ => sv
                        .policy
                        .revoke_node_entitlements_before(&value, at, until, &NoSockets),
                };
                Value::Null
            }
            "verify" => match sv
                .policy
                .verify_entitlement_token_for(s(st, "token").as_bytes(), &s(st, "value"))
            {
                Ok(e) => json!([ent_json(Some(&e)), ""]),
                Err(e) => json!([null, e.to_string()]),
            },
            "is_revoked" => json!(sv.policy.is_jwt_revoked_at(
                &s(st, "token"),
                &s(st, "account"),
                &s(st, "nodeId"),
                time_of(i(st, "at"))
            )),
            "count" => {
                sv.counters.count(role(&s(st, "role")), b(st, "admitted"));
                sv.traffic_start();
                Value::Null
            }
            "bind" => {
                let ent = opt_ent(&st["ent"]);
                let rm = rooms
                    .entry(room_id)
                    .or_insert_with(|| RoomBilling::new(room_id as u64, &s(st, "nodeId")));
                sv.meter.bind_room_account(rm, ent.as_ref());
                sv.quota.bind_room(rm, ent.as_ref());
                json!(rm.account_id)
            }
            "admit" => match sv
                .meter
                .admit(rooms.get_mut(&room_id).unwrap(), b(st, "control"))
            {
                Ok(()) => json!([true, 0]),
                Err(c) => json!([false, c]),
            },
            "fits" => json!(
                sv.meter
                    .may_forward(&rooms[&room_id], i(st, "n") as usize, b(st, "control"))
                    == goat2_pen_relay::accounting::Forward::Go
            ),
            "charge" => {
                let k = socks
                    .entry(s(st, "sock"))
                    .or_insert((b(st, "control"), false));
                let rm = &rooms[&room_id];
                let listed = sv.traffic_nodes.contains(&rm.node_id);
                json!(sv.meter.charge_forwarded(
                    rm,
                    Charge {
                        n: i(st, "n") as usize,
                        control: k.0,
                        to_node: b(st, "toNode"),
                        session_over: &mut k.1,
                        traffic: &sv.traffic,
                        listed,
                    }
                ))
            }
            "usage" => match sv.meter.usage(&s(st, "account")) {
                None => Value::Null,
                Some(u) => json!([
                    u.month,
                    u.used,
                    u.to_node,
                    u.from_node,
                    u.control_free,
                    u.control_over
                ]),
            },
            "drop" => {
                let rm = rooms.get_mut(&room_id).unwrap();
                if let Some(a) = rm.acct.take() {
                    sv.meter.drop_account(&rm.account_id, Some(rm.id), &a);
                }
                if let Some(q) = rm.quota.take() {
                    sv.quota.release(&q);
                }
                json!(sv.meter.len())
            }
            "frame" => json!(
                sv.quota
                    .allow_frame(rooms.get_mut(&room_id).unwrap(), i(st, "n") as usize)
            ),
            "session" => json!(sv.quota.allow_session(rooms.get_mut(&room_id).unwrap())),
            "qstats" => {
                let q = sv.quota.stats(&s(st, "account"));
                json!([
                    q.byte_rejects,
                    q.frame_rejects,
                    q.session_rejects,
                    sv.quota.accounts()
                ])
            }
            "prune" => {
                sv.quota.prune();
                json!(sv.quota.accounts())
            }
            "write" => {
                let mut w = Vec::new();
                match sv.meter.write_meter(&mut w) {
                    Ok(()) => json!(String::from_utf8(w).unwrap()),
                    Err(e) => json!(e.to_string()),
                }
            }
            "restore" => json!(
                sv.meter
                    .restore_meter(s(st, "state").as_bytes())
                    .err()
                    .unwrap_or_default()
            ),
            "tsession" => {
                sv.traffic_start();
                let node = s(st, "nodeId");
                let t = SessionTally::new(&sv.traffic, &node, sv.traffic_nodes.contains(&node));
                t.add_to_node(st["to"].as_u64().unwrap_or_default());
                t.add_from_node(st["from"].as_u64().unwrap_or_default());
                t.finish(SessionEnd {
                    answered: b(st, "answered"),
                    admitted: GoTime::unix_milli(i(st, "admittedMs")),
                    ended: GoTime::unix_milli(i(st, "endedMs")),
                    by: s(st, "by"),
                    code: i(st, "code") as u16,
                });
                Value::Null
            }
            "tover" => {
                sv.traffic_start();
                let node = s(st, "nodeId");
                sv.traffic
                    .control_over(&node, sv.traffic_nodes.contains(&node), sv.now());
                Value::Null
            }
            "summarize" => {
                sv.traffic_start();
                let live: Vec<_> = st["live"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|l| goat2_pen_relay::accounting::LiveBytes {
                        node: s(l, "node"),
                        listed: b(l, "listed"),
                        to: l["to"].as_u64().unwrap_or_default(),
                        from: l["from"].as_u64().unwrap_or_default(),
                    })
                    .collect();
                sv.traffic.summarize(&live);
                Value::Null
            }
            "tstop" => {
                sv.traffic.stop(Duration::from_secs(10), &Vec::new);
                json!(String::from_utf8(sv.log.0.lock().unwrap().clone()).unwrap())
            }
            other => panic!("p3c: unknown op {other}"),
        };
        out.push(v);
    }
    Value::Array(out)
}

fn claims_of(c: &Value) -> JwtClaims {
    JwtClaims {
        jti: s(c, "jti"),
        subject: s(c, "sub"),
        node_id: s(c, "nodeId"),
        account_id: s(c, "accountId"),
        owner_lineage_id: s(c, "owner"),
        issued_at: time_of(i(c, "iat")),
        expires_at: time_of(i(c, "exp")),
        not_before: time_of(i(c, "nbf")),
    }
}

/// The Rust answer to one case.
pub async fn run(c: &Value) -> Value {
    match s(c, "kind").as_str() {
        "ent_verify" => {
            let sv = server(&c["server"]);
            let res = match &sv.verifier {
                Some(v) => v.verify_at(s(c, "token").as_bytes(), sv.now()),
                None => Err(goat2_pen_relay::policy::EntitlementError::Untrusted(None)),
            };
            match res {
                Err(e) => json!({"err": e.to_string(), "ent": null}),
                Ok(e) => json!({"err": null, "ent": ent_json(Some(&e)), "flags": [
                    e.can_relay(), e.onboarding(), e.has_control_scope(), e.has_uplink_scope(),
                    e.has_client_scope(), e.has_proxy_scope(), e.has_forbidden_proxy_claim(), e.is_unmetered(),
                    e.effective_rate_bytes_per_sec()
                ]}),
            }
        }
        "ent_sign" => match Entitlement::decode(s(c, "raw").as_bytes()) {
            Err(_) => json!({"decode": false}),
            Ok(e) => match sign_entitlement(&seed(1), &s(c, "kid"), &e) {
                Ok(t) => json!({"decode": true, "token": t}),
                Err(e) => json!({"decode": true, "err": e}),
            },
        },
        "jwt_verify" => {
            let life = secs(i(c, "maxLifeSecs"));
            let v: Box<dyn JwtVerifier> = if s(c, "alg") == "HS256" {
                Box::new(HmacJwtVerifier::new(s(c, "secret").as_bytes(), life))
            } else {
                Box::new(Ed25519JwtVerifier::new(&public(3), life))
            };
            let now = GoTime::unix(i(&c["server"], "now"), 0);
            let ns = |t: GoTime| {
                if t.is_zero() {
                    Value::Null
                } else {
                    json!(t.unix_nanos())
                }
            };
            match v.verify_request(&headers(&c["headers"], &|v| v.to_owned()), now) {
                Err(e) => json!({"err": e.to_string(), "claims": null}),
                Ok(None) => json!({"err": null, "claims": null}),
                Ok(Some(cl)) => json!({"err": null, "claims": [
                    cl.jti, cl.subject, cl.node_id, cl.account_id, cl.owner_lineage_id,
                    ns(cl.issued_at), ns(cl.expires_at), ns(cl.not_before)
                ]}),
            }
        }
        "jwt_sign" => {
            let cl = claims_of(&c["claims"]);
            if s(c, "alg") == "HS256" {
                match sign_hmac_jwt(s(c, "secret").as_bytes(), &cl) {
                    Ok(t) => json!({"token": t}),
                    Err(e) => json!({"err": e}),
                }
            } else {
                json!({"token": sign_ed25519_jwt(&seed(3), &cl)})
            }
        }
        "control_bearer" => {
            let h = headers(&c["headers"], &|v| v.to_owned());
            match extract_revocation_control_bearer_token(&h) {
                Ok(Some(t)) => json!([String::from_utf8_lossy(&t), true, false]),
                Ok(None) => json!(["", false, false]),
                Err(_) => {
                    // Go reports present=true with the error, except for nothing at all.
                    json!(["", true, true])
                }
            }
        }
        "time" => {
            let doc = format!("{{\"t\":{}}}", s(c, "raw"));
            let mut t = GoTime::ZERO;
            let ok = Raw::document(doc.as_bytes())
                .and_then(|raw| {
                    gojson::decode_struct(raw, &["t"], false, &mut t, |t, _, v| {
                        gojson::set_time(t, v)
                    })
                })
                .is_ok();
            if !ok {
                return json!({"ok": false});
            }
            let js = t.format_rfc3339_nano().map(|x| format!("\"{x}\""));
            json!({"ok": true, "zero": t.is_zero(), "nanos": t.unix_nanos(), "json": js})
        }
        "float" => Value::Array(
            c["floats"]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| json!(gojson::go_float(x.as_f64().unwrap()).unwrap()))
                .collect(),
        ),
        "source_key" => {
            let sv = server(&c["server"]);
            let peer: SocketAddr = s(c, "remote").parse().unwrap();
            json!(client_source_key(
                sv.policy.config(),
                peer,
                &headers(&c["headers"], &|v| v.to_owned())
            ))
        }
        "subproto" => {
            let h = headers(&c["headers"], &|v| v.to_owned());
            let p = parse_tunnel_subprotocols(&h);
            let q = s(c, "query");
            json!([
                p.pen_v2,
                String::from_utf8_lossy(&p.ticket),
                p.error.unwrap_or_default(),
                has_forbidden_auth_query(Some(q.as_str()))
            ])
        }
        "steps" => steps(c).await,
        other => panic!("p3c: unknown kind {other}"),
    }
}
