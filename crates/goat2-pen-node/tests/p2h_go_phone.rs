//! Phone admission, account verification and pairing against the live Rust daemon. Result lines from
//! the Go phone and its account exchange at `2b747c0bf5` are compared alongside the live assertions.
#![cfg(unix)]

#[path = "p2h_support.rs"]
mod support;

use goat2_pen_proto::identity::{PenIdentity, encode_b64url};
use goat2_pen_proto::noise::{KIND_ACCOUNT, KIND_JOIN, KIND_SESSION, SessionPayload};
// computed apart from the node's own code
use goat2_pen_testkit::pairing::{pair_code, pair_sas};
use serde_json::{Value, json};
use subtle::ConstantTimeEq as _;
use support::*;

fn phone() -> ([u8; 32], PenIdentity) {
    let priv_: [u8; 32] = rand::random();
    (priv_, PenIdentity::from_phone_noise_key(priv_).unwrap())
}

fn recording() -> Vec<Value> {
    serde_json::from_str::<Value>(include_str!("go_recorded/p2h_go_phone.json")).unwrap()["results"]
        .as_array()
        .unwrap()
        .clone()
}

async fn run(h: &H, p: p2d::TestInitiator, index: usize) -> Value {
    assert!(h.node.sessions.accept_queue().put(p.conn.clone()).await);
    p.result_as_go(&recording()[index]).await
}

fn goat2() -> Value {
    json!({"v": 1, "stream": "service", "name": "goat2", "refusal": 1})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn phones_are_admitted_and_refused_as_recorded_by_go() {
    let h = H::start().await;
    let k = [13; 32];
    let me = PenIdentity::from_phone_noise_key(k).unwrap();
    h.regs
        .list(vec![H::entry(&PenIdentity::generate().unwrap())]);
    let recorded: Value =
        serde_json::from_str(include_str!("go_recorded/p2h_go_phone.json")).unwrap();
    assert_eq!(me.noise_pub_b64(), recorded["fixedPhoneNoisePub"]);
    let p = p2d::TestInitiator::start(
        &case(&h, KIND_SESSION, goat2(), None),
        PenIdentity::from_phone_noise_key(k).unwrap(),
        None,
    );
    assert_eq!(
        p.noise_pub,
        *me.noise_pub(),
        "the phone identity rule matches Go's"
    );
    let r = run(&h, p, 2).await;
    assert_eq!(
        (r["code"].as_u64(), r["refused"].as_str()),
        (Some(4401), Some("unlisted")),
        "{r}"
    );

    h.regs.list(vec![H::entry(&me)]);
    let r = run(
        &h,
        p2d::TestInitiator::start(
            &case(&h, KIND_SESSION, goat2(), None),
            PenIdentity::from_phone_noise_key(k).unwrap(),
            None,
        ),
        3,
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
        p2d::TestInitiator::start(
            &case(&h, KIND_SESSION, both, None),
            PenIdentity::from_phone_noise_key(k).unwrap(),
            None,
        ),
        4,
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
async fn a_browser_with_an_assertion_is_account_verified() {
    let h = H::start().await;
    h.regs.list(vec![]);
    let (k, me) = phone();
    let mut p = goat2();
    p["assertion"] =
        serde_json::from_str(&h.login.assertion_json(me.noise_pub(), &me.sign_pub_b64())).unwrap();
    let r = run(
        &h,
        p2d::TestInitiator::start(
            &case(&h, KIND_SESSION, p, None),
            PenIdentity::from_phone_noise_key(k).unwrap(),
            None,
        ),
        0,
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
async fn a_pairing_carries_the_initiators_handshake_sas() {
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
        p2d::TestInitiator::start(
            &case(&h, KIND_JOIN, payload, Some(psk)),
            PenIdentity::from_phone_noise_key(k).unwrap(),
            None,
        ),
        1,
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

/// The live version of Go's account phone exchange, including the constant-time SAS check.
async fn account_phone(
    h: &H,
    phone: &PenIdentity,
    assertion: &str,
    label: &str,
    platform: &str,
) -> Value {
    let label = label.trim();
    let platform = platform.trim().to_ascii_lowercase();
    let mut payload = SessionPayload::service(label, false);
    payload.stream = "account-phone".into();
    let connection = h.open(phone, KIND_ACCOUNT, &payload, None).await.unwrap();
    let assertion: Value = serde_json::from_str(assertion).unwrap();
    let request = format!(
        r#"{{"t":"phone-admit","assertion":{assertion},"deviceName":{},"platform":{}}}"#,
        json!(label),
        json!(platform)
    );
    connection.send_raw(request.as_bytes()).await.unwrap();
    let response = connection.recv_raw().await;
    connection.conn.close(1000).await;
    let bytes = match response {
        Ok(bytes) => bytes,
        Err(e) => return json!({"code": e.code()}),
    };
    assert!(bytes.len() <= 4096);
    let mut reply: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(reply["t"], "queued");
    assert!(!reply["id"].as_str().unwrap().is_empty());
    let expected = pair_code(&pair_sas(&connection.handshake_hash));
    assert!(bool::from(
        reply["code"]
            .as_str()
            .unwrap()
            .as_bytes()
            .ct_eq(expected.as_bytes())
    ));
    reply["ok"] = json!(true);
    reply["requestId"] = reply["id"].clone();
    reply["pairCode"] = reply["code"].clone();
    reply
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_phone_completes_an_account_phone_admission() {
    let h = H::start().await;
    let (_, me) = phone();
    let assertion = h.login.assertion_json(me.noise_pub(), &me.sign_pub_b64());
    let (label, platform) = (" Go Phone ", "iOS");
    let r = account_phone(&h, &me, &assertion, label, platform).await;
    let recording = recording();
    for asked in recording[5..].iter().map(|r| &r["asked"]) {
        assert_eq!(asked["kind"], KIND_ACCOUNT);
        assert_eq!(asked["P2H_LABEL"], label);
        assert_eq!(asked["P2H_PLATFORM"], platform);
    }
    assert_eq!(recording.len(), 7);
    let (admitted, refused) = (&recording[5]["answer"], &recording[6]["answer"]);
    assert_eq!(r["ok"], admitted["ok"]);
    assert_eq!(r["machineName"], admitted["machineName"]);
    assert_eq!(r["machineName"], "node-a");
    assert_eq!(r["nodeId"], h.node.core.keys().node_id.as_str());
    assert_eq!(r["noisePub"], h.node.core.keys().noise_pub.as_str());
    assert!(!r["expiresAt"].as_str().unwrap().is_empty());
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

    // An assertion for a different Noise key is still refused on the wire.
    let (_, other) = phone();
    let r = account_phone(&h, &other, &assertion, label, platform).await;
    assert_eq!(r["code"], refused["code"], "{r}");
    assert_eq!(r["code"], 4401, "{r}");
    h.node.stop().await;
}
