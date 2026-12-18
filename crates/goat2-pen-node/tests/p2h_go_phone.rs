//! G2b for lane P2-H with the Go reference phone: Go's own session initiator (P1-A's `cmd/initiator`, built with a
//! `go build -overlay` file that fixes the phone's Noise key through `phoneoracle.IdentityFromNoiseKey` and adds
//! `phoneoracle.ExchangeAccountPhoneAdmit`) against the Rust node: a listed phone, the explained `unlisted`, both
//! credentials refused plainly, a same-account browser with a Go-encoded assertion, a pairing whose identity line
//! carries the SAS of Go's own handshake hash, and the account phone exchange, where the Go phone checks the node's
//! six-digit code against its own handshake in constant time.
#![cfg(unix)]

#[path = "p2h_support.rs"]
mod support;

use goat2_pen_proto::identity::{PenIdentity, encode_b64url};
use goat2_pen_proto::noise::{KIND_JOIN, KIND_SESSION, pair_sas};
use serde_json::{Value, json};
use support::*;

fn phone() -> ([u8; 32], PenIdentity) {
    let priv_: [u8; 32] = rand::random();
    (priv_, PenIdentity::from_phone_noise_key(priv_).unwrap())
}

async fn run(h: &H, p: GoPhone) -> Value {
    assert!(h.node.sessions.accept_queue().put(p.conn.clone()).await);
    p.result().await
}

fn goat2() -> Value {
    json!({"v": 1, "stream": "service", "name": "goat2", "refusal": 1})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn go_phones_are_admitted_and_refused_as_go_does() {
    let h = H::start().await;
    let (k, me) = phone();
    h.regs
        .list(vec![H::entry(&PenIdentity::generate().unwrap())]);
    let p = GoPhone::spawn("client", &k, &case(&h, KIND_SESSION, goat2(), None), &[]);
    assert_eq!(
        p.noise_pub,
        *me.noise_pub(),
        "the phone identity rule matches Go's"
    );
    let r = run(&h, p).await;
    assert_eq!(
        (r["code"].as_u64(), r["refused"].as_str()),
        (Some(4401), Some("unlisted")),
        "{r}"
    );

    h.regs.list(vec![H::entry(&me)]);
    let r = run(
        &h,
        GoPhone::spawn("client", &k, &case(&h, KIND_SESSION, goat2(), None), &[]),
    )
    .await;
    assert_eq!(r["ok"], true, "{r}");
    let j = h.program.line(0).await;
    assert_eq!(j["client"]["id"], H::entry(&me).id.as_str());
    assert_eq!(j["client"]["noisePub"], me.noise_pub_b64().as_str());

    let mut both = goat2();
    both["assertion"] =
        serde_json::from_str(&h.login.assertion_json(me.noise_pub(), &me.sign_pub_b64())).unwrap();
    both["tempWebGrant"] = json!({"v": 1});
    let r = run(
        &h,
        GoPhone::spawn("client", &k, &case(&h, KIND_SESSION, both, None), &[]),
    )
    .await;
    assert_eq!(
        (r["code"].as_u64(), r.get("refused")),
        (Some(4401), None),
        "plain, never explained: {r}"
    );
    h.node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_go_browser_with_an_assertion_is_account_verified() {
    let h = H::start().await;
    h.regs.list(vec![]);
    let (k, me) = phone();
    let mut p = goat2();
    p["assertion"] =
        serde_json::from_str(&h.login.assertion_json(me.noise_pub(), &me.sign_pub_b64())).unwrap();
    let r = run(
        &h,
        GoPhone::spawn("client", &k, &case(&h, KIND_SESSION, p, None), &[]),
    )
    .await;
    assert_eq!(r["ok"], true, "{r}");
    let j = h.program.line(0).await;
    assert_eq!(j["client"]["accountVerified"], true);
    assert_eq!(
        j["client"]["id"],
        goat2_pen_node::clients::web_account_client_id(me.noise_pub()).as_str()
    );
    h.node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_go_pairing_carries_the_sas_of_gos_handshake() {
    let h = H::start().await;
    let psk: [u8; 32] = rand::random();
    let id = encode_b64url(&[9u8; 12]);
    h.regs.st.lock().unwrap().invite = Some(Invite {
        instance: 1,
        id: id.clone(),
        psk,
        expires_ms: now_ms() + 600_000,
        budget: 4,
        burned: false,
    });
    let (k, me) = phone();
    let payload = json!({"v": 1, "stream": "service-pair", "invite": id, "name": "goat2"});
    let r = run(
        &h,
        GoPhone::spawn("client", &k, &case(&h, KIND_JOIN, payload, Some(psk)), &[]),
    )
    .await;
    assert_eq!(r["ok"], true, "{r}");
    let hh: Vec<u8> = (0..64)
        .step_by(2)
        .map(|i| u8::from_str_radix(&r["handshakeHash"].as_str().unwrap()[i..i + 2], 16).unwrap())
        .collect();
    let j = h.program.line(0).await;
    assert_eq!(
        j["pairing"]["sas"],
        encode_b64url(&pair_sas(&hh.try_into().unwrap())).as_str()
    );
    assert_eq!(j["pairing"]["noisePub"], me.noise_pub_b64().as_str());
    assert!(
        h.regs
            .st
            .lock()
            .unwrap()
            .told
            .contains(&format!("invite-burned {id}"))
    );
    h.node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_go_phone_oracle_completes_an_account_phone_admission() {
    let h = H::start().await;
    let (k, me) = phone();
    let assertion = h.login.assertion_json(me.noise_pub(), &me.sign_pub_b64());
    let env = [
        ("P2H_ASSERTION", assertion.as_str()),
        ("P2H_LABEL", " Go Phone "),
        ("P2H_PLATFORM", "iOS"),
    ];
    let r = run(
        &h,
        GoPhone::spawn("admit", &k, &case(&h, 4, json!({}), None), &env),
    )
    .await;
    assert_eq!(
        r["ok"], true,
        "the Go phone verified the node's code against its own handshake: {r}"
    );
    assert_eq!(r["machineName"], "node-a");
    assert_eq!(r["nodeId"], h.node.core.keys().node_id.as_str());
    assert_eq!(r["noisePub"], h.node.core.keys().noise_pub.as_str());
    let pending = h.op(json!({"op": "phone.account.pending"})).await;
    let req = &pending["requests"][0];
    assert_eq!(req["id"], r["requestId"]);
    assert_eq!(req["code"], r["pairCode"]);
    assert_eq!(req["deviceName"], "Go Phone");
    assert_eq!(req["platform"], "ios");
    let ans = h
        .op(json!({"op": "phone.account.answer", "id": r["requestId"], "accept": true}))
        .await;
    assert_eq!(ans["noisePub"], me.noise_pub_b64().as_str());

    // An assertion bound to another phone's key: the node closes 4401 and the Go phone reports it.
    let (k2, _) = phone();
    let r = run(
        &h,
        GoPhone::spawn("admit", &k2, &case(&h, 4, json!({}), None), &env),
    )
    .await;
    assert_eq!(r["code"], 4401, "{r}");
    h.node.stop().await;
}
