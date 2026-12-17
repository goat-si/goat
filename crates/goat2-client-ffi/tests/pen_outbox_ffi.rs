//! L2-D-wire: the offline outbox v3 through the FFI surface (\`src/pen_outbox_ffi.rs\`), driven with the Go vectors of
//! L2-CD-core (\`goat2-mobile-transport/tests/fixtures/svc_l2cd/go_vectors.json\`) and the real core.
//!

use goat2_client_ffi::{MAX_SEALED_STATE_CHARS, PenOutboxError, PenOutboxRegistry};
use goat2_mobile_transport::pen::identity::{
    PenIdentity, decode_b64url, encode_b64url, verify_ed25519,
};
use serde_json::{Value, json};

fn vectors() -> Value {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../goat2-mobile-transport/tests/fixtures/svc_l2cd/go_vectors.json"
    );
    serde_json::from_str(&std::fs::read_to_string(path).expect("go vectors")).expect("json")
}

fn s<'a>(v: &'a Value, path: &str) -> &'a str {
    v.pointer(path).and_then(Value::as_str).expect(path)
}

fn n(v: &Value, path: &str) -> f64 {
    v.pointer(path).and_then(Value::as_i64).expect(path) as f64
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex"))
        .collect()
}

fn hex_b64(s: &str) -> String {
    encode_b64url(&unhex(s))
}

fn code(err: PenOutboxError) -> String {
    match err {
        PenOutboxError::Failed { code, .. } => code,
    }
}

fn err_code<T: std::fmt::Debug>(r: Result<T, PenOutboxError>) -> String {
    code(r.expect_err("an error"))
}

/// The Go vectors' phone: Ed25519 seed 7s, noise key 0xf8s (svc_l2cd_common::identity(7)).
fn go_phone_identity() -> String {
    json!({ "noiseKey": encode_b64url(&[0xf8; 32]), "signKey": encode_b64url(&[7; 32]) })
        .to_string()
}

fn go_outbox(reg: &PenOutboxRegistry, v: &Value) -> u64 {
    reg.create(
        json!({
            "identity": { "noiseKey": encode_b64url(&[0xf8; 32]), "signKey": encode_b64url(&[7; 32]) },
            "deviceId": s(v, "/outbox/deviceId"),
            "hostNodeId": s(v, "/outbox/hostNodeId"),
            "recipientKey": hex_b64(s(v, "/outbox/phoneScalar")),
            "hostSignPub": hex_b64(s(v, "/outbox/hostPub")),
        })
        .to_string(),
    )
    .expect("create")
}

fn h(handle: u64) -> f64 {
    handle as f64
}

#[test]
fn go_downlinks_open_through_the_ffi_like_the_go_bridge() {
    let reg = PenOutboxRegistry::new();
    let v = vectors();
    let t0 = n(&v, "/outbox/t0");
    let o = go_outbox(&reg, &v);
    let recipient = decode_b64url(&reg.recipient_public_key(h(o)).expect("key")).expect("b64");
    assert_eq!((recipient.len(), recipient[0]), (65, 4));

    let msg = reg
        .open_downlink_json(h(o), hex_b64(s(&v, "/outbox/hostCrateMessage")), t0 + 1.0)
        .expect("host crate message");
    assert_eq!(
        serde_json::from_str::<Value>(&msg).expect("json"),
        json!({ "kind": 1, "requestId": "msg-interop", "sequence": 1, "payload": encode_b64url(b"hello from host") })
    );
    let grant = reg
        .open_downlink_json(h(o), hex_b64(s(&v, "/outbox/hostCrateGrant")), t0 + 1.0)
        .expect("host crate grant");
    let grant: Value = serde_json::from_str(&grant).expect("json");
    assert_eq!(grant["kind"], 2);
    assert!(
        grant.get("payload").is_none(),
        "a grant has no payload: {grant}"
    );
    assert_eq!(reg.uplink_epoch(h(o)).expect("epoch"), 1);

    let go_msg = hex_b64(s(&v, "/outbox/downlinkMessage"));
    let d: Value = serde_json::from_str(
        &reg.open_downlink_json(h(o), go_msg.clone(), t0 + 2.0)
            .expect("go message"),
    )
    .expect("json");
    assert_eq!(d["requestId"], s(&v, "/outbox/downlinkRequestId"));
    assert_eq!(d["sequence"].as_f64(), Some(n(&v, "/outbox/downlinkSeq")));
    assert_eq!(
        decode_b64url(d["payload"].as_str().expect("payload")).expect("b64"),
        s(&v, "/outbox/downlinkPayload").as_bytes()
    );
    // not committed yet: the redelivery opens again
    reg.open_downlink_json(h(o), go_msg.clone(), t0 + 2.0)
        .expect("redelivery");
    reg.commit_downlink(h(o), n(&v, "/outbox/downlinkSeq"))
        .expect("commit");
    assert_eq!(
        err_code(reg.open_downlink_json(h(o), go_msg, t0 + 2.0)),
        "ERR_OFFLINE_REPLAY"
    );
    reg.open_downlink_json(h(o), hex_b64(s(&v, "/outbox/downlinkGrant")), t0 + 3.0)
        .expect("go grant");
    assert_eq!(
        reg.uplink_epoch(h(o)).expect("epoch") as f64,
        n(&v, "/outbox/grantEpoch")
    );

    assert_eq!(
        err_code(reg.open_downlink_json(h(o), "not base64!".into(), t0)),
        "ERR_OFFLINE_INVALID"
    );
    let mut tampered = unhex(s(&v, "/outbox/downlinkMessage"));
    let mid = tampered.len() / 2;
    tampered[mid] ^= 1;
    assert_eq!(
        err_code(reg.open_downlink_json(h(o), encode_b64url(&tampered), t0 + 2.0)),
        "ERR_OFFLINE_UNTRUSTED"
    );
    assert!(reg.close(h(o)));
}

#[test]
fn go_sealed_state_restores_with_the_hex_key_and_fails_closed() {
    let reg = PenOutboxRegistry::new();
    let v = vectors();
    let sealed = hex_b64(s(&v, "/outbox/sealedState"));
    let dek = s(&v, "/outbox/dek").to_owned();
    let o = reg
        .restore(sealed.clone(), dek.to_uppercase(), go_phone_identity())
        .expect("restore go state (hex in either case)");
    assert_eq!(reg.pending_count(h(o)).expect("pending"), 2);
    assert_eq!(reg.uplink_epoch(h(o)).expect("epoch"), 2);
    assert_eq!(reg.tombstone(h(o)).expect("tombstone"), "");

    let tomb = reg
        .revoke(
            h(o),
            s(&v, "/outbox/tombstoneReason").into(),
            n(&v, "/outbox/tombstoneAtMs"),
        )
        .expect("revoke");
    assert_eq!(tomb, s(&v, "/outbox/tombstone"));
    // a second revoke returns the first tombstone
    assert_eq!(reg.revoke(h(o), "other".into(), 1.0).expect("again"), tomb);
    assert_eq!(reg.tombstone(h(o)).expect("tombstone"), tomb);
    assert_eq!(reg.pending_count(h(o)).expect("pending"), 0);
    assert_eq!(reg.uplink_epoch(h(o)).expect("epoch"), 0);
    assert_eq!(reg.recipient_public_key(h(o)).expect("key"), "");
    assert_eq!(reg.release(h(o), "t".into()).expect("release"), 0);
    assert_eq!(reg.purge(h(o), 1.0).expect("purge"), 0);
    for c in [
        err_code(reg.enqueue_approval(h(o), "r".into(), encode_b64url(b"x"), 1000.0, 1.0)),
        err_code(reg.lease_json(h(o), 1.0, 1000.0, 1.0)),
        err_code(reg.ack(h(o), "t".into(), "1".into(), 1.0)),
        err_code(reg.export_sealed_state(h(o), dek.clone())),
        err_code(reg.commit_downlink(h(o), 1.0)),
        err_code(reg.open_downlink_json(h(o), hex_b64(s(&v, "/outbox/downlinkMessage")), 1.0)),
    ] {
        assert_eq!(c, "ERR_OFFLINE_REVOKED");
    }
    assert!(reg.close(h(o)));

    // a lost key fails closed (the app wipes): wrong key, bad hex, short hex, bad base64, truncation
    let mut wrong = dek.clone().into_bytes();
    wrong[0] = if wrong[0] == b'0' { b'1' } else { b'0' };
    let truncated = encode_b64url(&unhex(s(&v, "/outbox/sealedState"))[..20]);
    for (sealed, key) in [
        (sealed.clone(), String::from_utf8(wrong).expect("utf8")),
        (sealed.clone(), "zz".repeat(32)),
        (sealed.clone(), dek[..62].to_owned()),
        (sealed.clone(), String::new()),
        ("not base64!".to_owned(), dek.clone()),
        (truncated, dek.clone()),
        (String::new(), dek.clone()),
    ] {
        assert_eq!(
            err_code(reg.restore(sealed, key, go_phone_identity())),
            "ERR_SEALED_KEY_LOST"
        );
    }
    // a bad identity is refused before the sealed bytes are looked at, so it never causes a wipe
    for identity in [
        "{}".to_owned(),
        "not json".to_owned(),
        json!({ "noiseKey": encode_b64url(&[1; 31]) }).to_string(),
        json!({ "noiseKey": encode_b64url(&[1; 32]), "signKey": "!!" }).to_string(),
        json!({ "noiseKey": encode_b64url(&[1; 32]), "extra": 1 }).to_string(),
    ] {
        assert_eq!(
            err_code(reg.restore("not base64!".into(), String::new(), identity)),
            "ERR_OFFLINE_INVALID"
        );
    }
}

/// The signer field of an uplink envelope: \`header | signer(32) | salt(32) | nonce(12) | ct+tag | sig(64)\`.
fn uplink_signer_and_check(env: &[u8], expected_signer: &[u8; 32]) {
    let mut at = 30;
    for _ in 0..3 {
        let len = u16::from_be_bytes([env[at], env[at + 1]]) as usize;
        at += 2 + len;
    }
    assert_eq!(&env[at..at + 32], expected_signer, "approval signer");
    let (body, sig) = env.split_at(env.len() - 64);
    let mut signed = b"goat-offline-trust-v3-sig\0".to_vec();
    signed.extend_from_slice(body);
    verify_ed25519(expected_signer, &signed, sig).expect("approval signature");
}

#[test]
fn approvals_round_trip_through_lease_ack_export_and_restore() {
    let reg = PenOutboxRegistry::new();
    let v = vectors();
    let t0 = n(&v, "/outbox/t0");
    let noise = [0x33u8; 32];
    let identity = json!({ "noiseKey": encode_b64url(&noise) });
    let o = reg
        .create(
            json!({
                "identity": identity,
                "deviceId": s(&v, "/outbox/deviceId"),
                "hostNodeId": s(&v, "/outbox/hostNodeId"),
                "recipientKey": hex_b64(s(&v, "/outbox/phoneScalar")),
                "hostSignPub": hex_b64(s(&v, "/outbox/hostPub")),
                "maxDepth": 8,
                "maxPayload": 1024,
            })
            .to_string(),
        )
        .expect("create");
    assert_eq!(
        err_code(reg.enqueue_approval(h(o), "a-1".into(), encode_b64url(b"{}"), 60_000.0, t0)),
        "ERR_OFFLINE_NO_UPLINK_KEY"
    );
    reg.open_downlink_json(h(o), hex_b64(s(&v, "/outbox/hostCrateGrant")), t0 + 1.0)
        .expect("grant");
    let payload = encode_b64url(br#"{"decision":"allow"}"#);
    assert_eq!(
        reg.enqueue_approval(h(o), "a-1".into(), payload.clone(), 60_000.0, t0 + 2.0)
            .expect("enqueue"),
        1
    );
    assert_eq!(
        err_code(reg.enqueue_approval(h(o), "a-1".into(), payload.clone(), 60_000.0, t0 + 2.0)),
        "ERR_OFFLINE_ALREADY_ANSWERED"
    );
    assert_eq!(
        err_code(reg.enqueue_approval(
            h(o),
            "big".into(),
            encode_b64url(&[0; 1025]),
            60_000.0,
            t0 + 2.0
        )),
        "ERR_OFFLINE_PAYLOAD_TOO_LARGE"
    );
    assert_eq!(
        reg.enqueue_approval(h(o), "a-2".into(), payload.clone(), 60_000.0, t0 + 2.0)
            .expect("enqueue"),
        2
    );
    assert_eq!(
        err_code(reg.enqueue_approval(
            h(o),
            "a-3".into(),
            "bad base64!".into(),
            60_000.0,
            t0 + 2.0
        )),
        "ERR_OFFLINE_INVALID"
    );

    let lease: Value = serde_json::from_str(
        &reg.lease_json(h(o), 10.0, 30_000.0, t0 + 3.0)
            .expect("lease"),
    )
    .expect("json");
    let token = lease["token"].as_str().expect("token").to_owned();
    let items = lease["items"].as_array().expect("items");
    assert_eq!(items.len(), 2);
    assert_eq!(
        (
            items[0]["sequence"].as_i64(),
            items[0]["requestId"].as_str()
        ),
        (Some(1), Some("a-1"))
    );
    let signer = *PenIdentity::from_phone_noise_key(noise)
        .expect("identity")
        .sign_pub();
    for item in items {
        uplink_signer_and_check(
            &decode_b64url(item["envelope"].as_str().expect("envelope")).expect("b64"),
            &signer,
        );
    }
    // leased entries are not handed out again while the lease holds
    let again: Value = serde_json::from_str(
        &reg.lease_json(h(o), 10.0, 30_000.0, t0 + 4.0)
            .expect("lease"),
    )
    .expect("json");
    assert_eq!(again["items"].as_array().map(Vec::len), Some(0));
    assert_eq!(
        err_code(reg.ack(h(o), "other".into(), "1".into(), t0 + 4.0)),
        "ERR_OFFLINE_UNKNOWN_LEASE"
    );
    assert_eq!(
        err_code(reg.ack(h(o), token.clone(), "x".into(), t0 + 4.0)),
        "ERR_OFFLINE_INVALID"
    );
    assert_eq!(
        reg.ack(h(o), token.clone(), "1".into(), t0 + 4.0)
            .expect("ack"),
        1
    );
    assert_eq!(reg.release(h(o), token).expect("release"), 1);
    assert_eq!(reg.pending_count(h(o)).expect("pending"), 1);

    let dek = "ab".repeat(32);
    assert_eq!(
        err_code(reg.export_sealed_state(h(o), "ab".into())),
        "ERR_SEALED_KEY_LOST"
    );
    let sealed = reg.export_sealed_state(h(o), dek.clone()).expect("export");
    decode_b64url(&sealed).expect("sealed state is unpadded base64url");
    assert!(reg.close(h(o)));

    let r = reg
        .restore(sealed, dek, identity.to_string())
        .expect("restore");
    assert_eq!(reg.pending_count(h(r)).expect("pending"), 1);
    assert_eq!(reg.uplink_epoch(h(r)).expect("epoch"), 1);
    // the answer record survives the snapshot: first reply wins across restore
    assert_eq!(
        err_code(reg.enqueue_approval(h(r), "a-1".into(), payload, 60_000.0, t0 + 5.0)),
        "ERR_OFFLINE_ALREADY_ANSWERED"
    );
    // expired approvals are purged
    assert_eq!(reg.purge(h(r), t0 + 2.0 + 60_000.0).expect("purge"), 1);
    assert!(reg.close(h(r)));
}

#[test]
fn an_empty_recipient_key_is_generated_in_rust() {
    let reg = PenOutboxRegistry::new();
    let v = vectors();
    let make = |recipient: Option<&str>| {
        let mut options = json!({
            "identity": { "noiseKey": encode_b64url(&[5; 32]) },
            "deviceId": "phone-z",
            "hostNodeId": "host-z",
            "hostSignPub": hex_b64(s(&v, "/outbox/hostPub")),
        });
        if let Some(r) = recipient {
            options["recipientKey"] = json!(r);
        }
        reg.create(options.to_string()).expect("create")
    };
    let a = make(Some(""));
    let b = make(None);
    let ka = decode_b64url(&reg.recipient_public_key(h(a)).expect("key")).expect("b64");
    let kb = decode_b64url(&reg.recipient_public_key(h(b)).expect("key")).expect("b64");
    assert_eq!((ka.len(), ka[0], kb.len(), kb[0]), (65, 4, 65, 4));
    assert_ne!(ka, kb, "fresh keys");
    assert!(reg.close(h(a)) && reg.close(h(b)));
}

#[test]
fn create_options_are_strict() {
    let reg = PenOutboxRegistry::new();
    let v = vectors();
    let good = json!({
        "identity": { "noiseKey": encode_b64url(&[5; 32]) },
        "deviceId": "phone-z",
        "hostNodeId": "host-z",
        "hostSignPub": hex_b64(s(&v, "/outbox/hostPub")),
    });
    let with = |key: &str, value: Value| {
        let mut o = good.clone();
        o[key] = value;
        o.to_string()
    };
    let without = |key: &str| {
        let mut o = good.clone();
        o.as_object_mut().expect("object").remove(key);
        o.to_string()
    };
    for bad in [
        "not json".to_owned(),
        "[]".to_owned(),
        with("extra", json!(1)),
        without("deviceId"),
        without("identity"),
        with("deviceId", json!("")),
        with("hostNodeId", json!("x".repeat(129))),
        with("hostSignPub", json!(encode_b64url(&[1; 31]))),
        with("recipientKey", json!(encode_b64url(&[0; 32]))),
        with("recipientKey", json!(encode_b64url(&[1; 31]))),
        with("maxDepth", json!(1.5)),
        with("maxPayload", json!(-1)),
        with("identity", json!({ "noiseKey": "" })),
    ] {
        assert_eq!(
            err_code(reg.create(bad.clone())),
            "ERR_OFFLINE_INVALID",
            "{bad}"
        );
    }
    let o = reg.create(good.to_string()).expect("good");
    assert!(reg.close(h(o)));
}

#[test]
fn numbers_from_js_must_be_safe_integers() {
    let reg = PenOutboxRegistry::new();
    let v = vectors();
    let o = go_outbox(&reg, &v);
    let payload = encode_b64url(b"x");
    for bad in [
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        1.5,
        9_007_199_254_740_992.0,
        -1.0,
    ] {
        assert_eq!(
            err_code(reg.enqueue_approval(h(o), "r".into(), payload.clone(), 1000.0, bad)),
            "ERR_OFFLINE_INVALID",
            "now {bad}"
        );
        assert_eq!(
            err_code(reg.lease_json(h(o), bad, 1000.0, 1.0)),
            "ERR_OFFLINE_INVALID",
            "max {bad}"
        );
        assert_eq!(
            err_code(reg.pending_count(bad)),
            "ERR_OFFLINE_INVALID",
            "handle {bad}"
        );
    }
    for bad in [f64::NAN, 1.5, 9_007_199_254_740_992.0] {
        assert_eq!(
            err_code(reg.commit_downlink(h(o), bad)),
            "ERR_OFFLINE_INVALID",
            "seq {bad}"
        );
        assert_eq!(
            err_code(reg.purge(h(o), bad)),
            "ERR_OFFLINE_INVALID",
            "purge {bad}"
        );
    }
    assert_eq!(
        err_code(reg.lease_json(h(o), 257.0, 1000.0, 1.0)),
        "ERR_OFFLINE_INVALID"
    );
    assert!(!reg.close(f64::NAN));
    assert!(reg.close(h(o)));
}

#[test]
fn handles_are_never_reused_and_capped() {
    let reg = PenOutboxRegistry::new();
    let v = vectors();
    let first = go_outbox(&reg, &v);
    assert!(reg.close(h(first)));
    assert!(!reg.close(h(first)), "closed once");
    assert_eq!(err_code(reg.pending_count(h(first))), "ERR_OFFLINE_HANDLE");
    assert_eq!(err_code(reg.pending_count(0.0)), "ERR_OFFLINE_HANDLE");
    let mut open = Vec::new();
    for _ in 0..64 {
        open.push(go_outbox(&reg, &v));
    }
    assert!(open.iter().all(|h| *h > first), "never reused");
    let mut sorted = open.clone();
    sorted.dedup();
    assert_eq!(sorted.len(), 64);
    let full = reg.create(
        json!({
            "identity": { "noiseKey": encode_b64url(&[5; 32]) },
            "deviceId": "d", "hostNodeId": "h",
            "hostSignPub": hex_b64(s(&v, "/outbox/hostPub")),
        })
        .to_string(),
    );
    assert_eq!(err_code(full), "ERR_OFFLINE_HANDLES_FULL");
    let sealed = hex_b64(s(&v, "/outbox/sealedState"));
    assert_eq!(
        err_code(reg.restore(sealed, s(&v, "/outbox/dek").into(), go_phone_identity())),
        "ERR_OFFLINE_HANDLES_FULL"
    );
    assert_eq!(reg.close_all(), 64);
    assert_eq!(
        err_code(reg.pending_count(h(open[0]))),
        "ERR_OFFLINE_HANDLE"
    );
    let after = go_outbox(&reg, &v);
    assert!(after > *open.last().expect("last"));
    assert!(reg.close(h(after)));
}

#[test]
fn registries_are_independent_and_dropping_one_closes_its_outboxes() {
    let v = vectors();
    let a = PenOutboxRegistry::new();
    let b = PenOutboxRegistry::new();
    let ha = go_outbox(&a, &v);
    let hb = go_outbox(&b, &v);
    assert_eq!(ha, hb, "each registry numbers its own handles");
    assert!(b.close(h(hb)));
    assert_eq!(a.pending_count(h(ha)).expect("a still open"), 0);
    assert_eq!(err_code(b.pending_count(h(hb))), "ERR_OFFLINE_HANDLE");
    go_outbox(&b, &v);
    assert_eq!(b.open_count(), 1);
    let weak = std::sync::Arc::downgrade(&b);
    drop(b);
    assert!(
        weak.upgrade().is_none(),
        "the registry and its outboxes are gone"
    );
    assert_eq!(a.open_count(), 1);
}

#[test]
fn error_reasons_never_carry_the_input() {
    let v = vectors();
    let reg = PenOutboxRegistry::new();
    let secret = encode_b64url(&[0x42; 31]);
    let dek = "c3".repeat(31);
    let errors = [
        reg.restore(
            "not base64!".into(),
            String::new(),
            json!({ "noiseKey": secret }).to_string(),
        )
        .expect_err("identity"),
        reg.restore(
            hex_b64(s(&v, "/outbox/sealedState")),
            dek.clone(),
            go_phone_identity(),
        )
        .expect_err("dek"),
        reg.create(json!({ "identity": { "noiseKey": secret } }).to_string())
            .expect_err("create"),
    ];
    for e in errors {
        let PenOutboxError::Failed { code, reason } = e.clone();
        let text = format!("{e} {e:?} {code} {reason}");
        assert!(!text.contains(&secret) && !text.contains(&dek), "{text}");
    }
}

#[test]
fn input_lengths_are_capped_before_decoding() {
    let v = vectors();
    let reg = PenOutboxRegistry::new();
    let o = go_outbox(&reg, &v);
    assert_eq!(
        err_code(reg.open_downlink_json(h(o), "A".repeat(96 * 1024 + 1), 1.0)),
        "ERR_OFFLINE_INVALID"
    );
    assert_eq!(
        err_code(reg.enqueue_approval(h(o), "r".into(), "A".repeat(87_383), 1000.0, 1.0)),
        "ERR_OFFLINE_PAYLOAD_TOO_LARGE"
    );
    assert_eq!(
        err_code(reg.ack(h(o), "t".repeat(65), "1".into(), 1.0)),
        "ERR_OFFLINE_INVALID"
    );
    assert_eq!(
        err_code(reg.ack(h(o), "t".into(), "1,".repeat(257), 1.0)),
        "ERR_OFFLINE_INVALID"
    );
    // an over-long sealed state is refused as invalid (kept), never as a lost key (wiped)
    assert_eq!(
        err_code(reg.restore(
            "A".repeat(MAX_SEALED_STATE_CHARS + 1),
            s(&v, "/outbox/dek").into(),
            go_phone_identity()
        )),
        "ERR_OFFLINE_INVALID"
    );
    assert_eq!(
        err_code(reg.create(format!("{{\"pad\":\"{}\"}}", "x".repeat(4096)))),
        "ERR_OFFLINE_INVALID"
    );
    // revoke never refuses: the reason is cut at 1 KiB (on a character boundary) and a bad time is 0
    let tomb: Value = serde_json::from_str(
        &reg.revoke(h(o), "한".repeat(600), f64::NAN)
            .expect("revoke"),
    )
    .expect("json");
    assert_eq!(tomb["atMs"], 0);
    assert_eq!(tomb["reason"].as_str().map(str::len), Some(1023));
}

/// A downlink header claiming a sequence JS cannot hold; the rest is filler of a plausible length.
#[test]
fn a_downlink_sequence_beyond_2_pow_53_is_refused_before_the_core_opens_it() {
    use goat2_mobile_transport::svc::outbox::{Header, KIND_MESSAGE};
    let v = vectors();
    let reg = PenOutboxRegistry::new();
    let o = go_outbox(&reg, &v);
    let t0 = n(&v, "/outbox/t0") as u64;
    let envelope = |seq: u64| {
        let mut env = Header {
            kind: KIND_MESSAGE,
            seq,
            issued_ms: t0,
            expires_ms: t0 + 60_000,
            epoch: 0,
            device_id: s(&v, "/outbox/deviceId").into(),
            host_id: s(&v, "/outbox/hostNodeId").into(),
            request_id: "r".into(),
        }
        .encode()
        .expect("header");
        env.extend_from_slice(&[9u8; 32 + 65 + 12 + 16 + 4 + 64]);
        encode_b64url(&env)
    };
    // the same filler with a safe sequence reaches the core, which refuses the signature
    assert_eq!(
        err_code(reg.open_downlink_json(h(o), envelope((1 << 53) - 1), t0 as f64 + 1.0)),
        "ERR_OFFLINE_UNTRUSTED"
    );
    let PenOutboxError::Failed { code, reason } = reg
        .open_downlink_json(h(o), envelope((1 << 53) + 1), t0 as f64 + 1.0)
        .expect_err("unsafe sequence");
    assert_eq!(
        (code.as_str(), reason.as_str()),
        ("ERR_OFFLINE_INVALID", "sequence beyond 2^53-1")
    );
}

/// Seals a hand-made state JSON as the core does (\`nonce | AES-256-GCM(json, aad)\`), unpadded base64url.
fn seal_state(plain: &str, dek: &[u8]) -> String {
    use aes_gcm::aead::{Aead, KeyInit, Payload};
    let cipher = aes_gcm::Aes256Gcm::new_from_slice(dek).expect("key");
    let nonce = [3u8; 12];
    let ct = cipher
        .encrypt(
            (&nonce).into(),
            Payload {
                msg: plain.as_bytes(),
                aad: b"goat-offline-outbox-state-v1",
            },
        )
        .expect("seal");
    let mut out = nonce.to_vec();
    out.extend_from_slice(&ct);
    encode_b64url(&out)
}

#[test]
fn sequences_stay_within_2_pow_53_minus_1_across_enqueue_lease_and_restore() {
    let v = vectors();
    let reg = PenOutboxRegistry::new();
    let dek_hex = s(&v, "/outbox/dek");
    let dek = unhex(dek_hex);
    let t0 = n(&v, "/outbox/t0");
    let mut state: Value = serde_json::from_str(s(&v, "/outbox/statePlain")).expect("state");
    let max = 9_007_199_254_740_991_i64;

    // the last representable sequence is refused: its successor could never be handed to JS
    state["nextSeq"] = json!(max);
    let o = reg
        .restore(
            seal_state(&state.to_string(), &dek),
            dek_hex.into(),
            go_phone_identity(),
        )
        .expect("restore");
    assert_eq!(
        err_code(reg.enqueue_approval(
            h(o),
            "late".into(),
            encode_b64url(b"x"),
            60_000.0,
            t0 + 20.0
        )),
        "ERR_OFFLINE_INVALID"
    );
    assert_eq!(
        err_code(reg.pending_count(h(o))),
        "ERR_OFFLINE_HANDLE",
        "the changed outbox is dropped"
    );

    // one below it is the last one handed out, and the state it leaves restores
    state["nextSeq"] = json!(max - 1);
    let o = reg
        .restore(
            seal_state(&state.to_string(), &dek),
            dek_hex.into(),
            go_phone_identity(),
        )
        .expect("restore");
    assert_eq!(
        reg.enqueue_approval(
            h(o),
            "last".into(),
            encode_b64url(b"x"),
            60_000.0,
            t0 + 20.0
        )
        .expect("enqueue"),
        (max - 1) as u64
    );
    let sealed = reg
        .export_sealed_state(h(o), dek_hex.into())
        .expect("export");
    let again = reg
        .restore(sealed, dek_hex.into(), go_phone_identity())
        .expect("restore at the boundary");
    let lease: Value = serde_json::from_str(
        &reg.lease_json(h(again), 256.0, 30_000.0, t0 + 21.0)
            .expect("lease"),
    )
    .expect("json");
    assert!(
        lease["items"]
            .as_array()
            .expect("items")
            .iter()
            .any(|i| i["sequence"].as_i64() == Some(max - 1))
    );

    // a stored entry beyond it is never leased to JS, and the lease is returned at once
    state["nextSeq"] = json!(max);
    for (i, entry) in state["entries"]
        .as_array_mut()
        .expect("entries")
        .iter_mut()
        .enumerate()
    {
        entry["seq"] = json!(max + 7 + i as i64);
    }
    let o = reg
        .restore(
            seal_state(&state.to_string(), &dek),
            dek_hex.into(),
            go_phone_identity(),
        )
        .expect("restore");
    for _ in 0..2 {
        assert_eq!(
            err_code(reg.lease_json(h(o), 256.0, 30_000.0, t0 + 21.0)),
            "ERR_OFFLINE_INVALID"
        );
    }
}

#[test]
fn a_full_queue_of_maximum_entries_fits_the_sealed_cap() {
    let v = vectors();
    let reg = PenOutboxRegistry::new();
    let t0 = n(&v, "/outbox/t0");
    let o = reg
        .create(
            json!({
                "identity": { "noiseKey": encode_b64url(&[0x33; 32]) },
                "deviceId": "<".repeat(128),
                "hostNodeId": s(&v, "/outbox/hostNodeId"),
                "recipientKey": hex_b64(s(&v, "/outbox/phoneScalar")),
                "hostSignPub": hex_b64(s(&v, "/outbox/hostPub")),
            })
            .to_string(),
        )
        .expect("create");
    // the grant is addressed to "phone-a", so this outbox cannot use it: build the same state under phone-a instead
    assert!(reg.close(h(o)));
    let o = go_outbox(&reg, &v);
    reg.open_downlink_json(h(o), hex_b64(s(&v, "/outbox/hostCrateGrant")), t0 + 1.0)
        .expect("grant");
    let payload = encode_b64url(&vec![0xa5; 64 * 1024]);
    let started = std::time::Instant::now();
    for i in 0..256 {
        let id = format!("{i:03}{}", "<".repeat(125));
        reg.enqueue_approval(h(o), id, payload.clone(), 604_800_000.0, t0 + 2.0)
            .expect("enqueue");
    }
    let enqueued = started.elapsed();
    reg.lease_json(h(o), 256.0, 30_000.0, t0 + 3.0)
        .expect("lease all");
    let dek = "5a".repeat(32);
    let started = std::time::Instant::now();
    let sealed = reg
        .export_sealed_state(h(o), dek.clone())
        .expect("export a full queue");
    let exported = started.elapsed();
    assert!(
        sealed.len() <= MAX_SEALED_STATE_CHARS,
        "{} > {MAX_SEALED_STATE_CHARS}",
        sealed.len()
    );
    let started = std::time::Instant::now();
    let r = reg
        .restore(sealed.clone(), dek, go_phone_identity())
        .expect("restore a full queue");
    let restored = started.elapsed();
    assert_eq!(reg.pending_count(h(r)).expect("pending"), 256);
    eprintln!(
        "full queue: {} sealed chars of {MAX_SEALED_STATE_CHARS}; enqueue x256 {enqueued:?}, export {exported:?}, restore {restored:?}",
        sealed.len()
    );
}
