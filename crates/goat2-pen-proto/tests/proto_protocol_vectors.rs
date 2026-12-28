//! Lane P1-A: the \`pen/protocol/vectors\` files that cover \`goat2-pen-proto\`'s own modules and facade: \`session.json\`
//! (every transcript through \`responder\`), \`servicepair.json\` (the service PSK reached through the admission callback),
//! \`identity.json\` and \`login.json\` (node identity and login proofs through the facade), \`relay.json\` (uplink challenge
//! through \`challenge\`, origins, frames, acks) and \`stream.json\`. \`token.json\` and \`service.json\` are checked by
//! \`tests/proto_tokens.rs\`.

use goat2_pen_proto::challenge;
use goat2_pen_proto::identity::{
    PenIdentity, decode_key_32, encode_b64url, valid_node_id, verify_ed25519,
};
use goat2_pen_proto::login::{
    Assertion, LoginBinding, LoginError, LoginKey, forget_message, login_kid, poll_message,
    register_message, start_message,
};
use goat2_pen_proto::noise::{
    InitiatorHandshake, KIND_JOIN, KIND_SESSION, PqMode, SessionPayload, invite_id, join_psk,
    pair_code, pair_sas, service_invite_id, service_psk,
};
use goat2_pen_proto::responder::route::{Facts, Route, route};
use goat2_pen_proto::responder::{Admit, Confirm, Established, ResponderPolicy, read_message1};
use goat2_pen_proto::stream::{PenStreamState, StreamRecord, TYPE_DATA};
use goat2_pen_proto::wire::{ChannelTag, MuxFrame, parse_ack, relay_origin};
use serde_json::Value;

fn vector(name: &str) -> Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../pen/protocol/vectors")
        .join(name);
    let raw = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&raw).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key]
        .as_str()
        .unwrap_or_else(|| panic!("no string {key} in {v}"))
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex"))
        .collect()
}

fn unhex_32(s: &str) -> [u8; 32] {
    unhex(s).try_into().expect("32 bytes")
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn identity(v: &Value) -> PenIdentity {
    PenIdentity::from_seeds(unhex_32(s(v, "signSeed")), unhex_32(s(v, "noisePriv"))).expect("seeds")
}

/// Run one Go transcript: Go's initiator side through the facade, the responder through \`responder\` with \`decide\`
/// choosing admission from the routed message 1, then the records both ways.
fn run_transcript(
    label: &str,
    resp: &PenIdentity,
    init: &PenIdentity,
    tr: &Value,
    payload: &SessionPayload,
    pq: PqMode,
    decide: impl FnOnce(u8, &SessionPayload) -> Admit,
) -> Established {
    let kind = tr["kind"].as_u64().expect("kind") as u8;
    let psk = tr["psk"].as_str().map(unhex_32);
    let (init_hs, msg1) = InitiatorHandshake::start_with_ephemeral(
        ChannelTag::Release,
        kind,
        &resp.node_id(),
        *resp.noise_pub(),
        init,
        psk,
        payload,
        pq,
        tr["payload1"].as_str().unwrap().contains("\"rekey\""),
        unhex_32(s(tr, "initiatorEphemeralPriv")),
    )
    .unwrap_or_else(|e| panic!("{label}: initiator: {e}"));
    assert_eq!(hex(&msg1), s(tr, "message1"), "{label}: message1");

    let policy = ResponderPolicy {
        channel: ChannelTag::Release,
        node_id: resp.node_id(),
        pq: PqMode::Prefer,
    };
    let m1 = read_message1(&policy, resp, &msg1).unwrap_or_else(|c| panic!("{label}: {c:?}"));
    let decision = decide(m1.kind(), m1.payload());
    let answer = m1
        .answer_with(
            resp,
            decision,
            unhex_32(s(tr, "responderEphemeralPriv")),
            tr["mlkemSeed"]
                .as_str()
                .map(|x| unhex(x).try_into().expect("64-byte seed")),
        )
        .unwrap_or_else(|c| panic!("{label}: answer closed {c:?}"));
    assert_eq!(
        hex(&answer.message2),
        s(tr, "message2"),
        "{label}: message2"
    );

    let kem_random = tr["mlkemEncapsulationRandom"]
        .as_str()
        .map_or([0u8; 32], unhex_32);
    let pending = init_hs
        .read_message2_with_kem_random(&answer.message2, kem_random)
        .expect("message 2");
    let (records, mut init_sec) = pending.confirm().expect("initiator confirm");
    if let Some(kem) = tr["kemRecord"].as_str() {
        assert_eq!(hex(&records[0]), kem, "{label}: kem record");
    }
    assert_eq!(
        hex(records.last().unwrap()),
        s(tr, "keyConfirmation"),
        "{label}: confirmation"
    );
    let mut confirming = answer.confirming;
    let mut established = None;
    for rec in &records {
        match confirming.on_record(rec) {
            Confirm::More(c) => confirming = *c,
            Confirm::Established(e) => {
                established = Some(*e);
                break;
            }
            Confirm::Close(c) => panic!("{label}: confirmation closed {c:?}"),
        }
    }
    let mut est = established.unwrap_or_else(|| panic!("{label}: not established"));
    assert_eq!(
        hex(&est.session.handshake_hash),
        s(tr, "handshakeHash"),
        "{label}: h"
    );
    let ct = init_sec
        .send
        .encrypt_record(s(tr, "initiatorRecordPlaintext").as_bytes())
        .unwrap();
    assert_eq!(
        hex(&ct),
        s(tr, "initiatorRecord"),
        "{label}: initiator record"
    );
    assert_eq!(
        est.session.recv.decrypt_record(&ct).unwrap(),
        s(tr, "initiatorRecordPlaintext").as_bytes()
    );
    let ct = est
        .session
        .send
        .encrypt_record(s(tr, "responderRecordPlaintext").as_bytes())
        .unwrap();
    assert_eq!(
        hex(&ct),
        s(tr, "responderRecord"),
        "{label}: responder record"
    );
    est
}

#[test]
fn session_json_through_the_responder() {
    let v = vector("session.json");
    let resp = identity(&v["responder"]);
    let init = identity(&v["initiator"]);
    assert_eq!(resp.node_id(), s(&v["responder"], "nodeId"));
    assert_eq!(resp.noise_pub_b64(), s(&v["responder"], "noisePub"));
    let secret = unhex(s(&v, "inviteSecret"));
    assert_eq!(invite_id(ChannelTag::Release, &secret), s(&v, "inviteId"));
    let member = Facts {
        member: true,
        ..Facts::default()
    };

    for (label, pq) in [
        ("ik", PqMode::Off),
        ("ikRekey", PqMode::Off),
        ("ikHybrid", PqMode::Prefer),
    ] {
        let est = run_transcript(
            label,
            &resp,
            &init,
            &v[label],
            &SessionPayload::tcp(22),
            pq,
            |kind, p| {
                assert!(
                    matches!(route(kind, p, member), Route::Member(_)),
                    "{label}: route"
                );
                Admit::Accept { psk: None }
            },
        );
        assert_eq!(est.kind, KIND_SESSION);
        assert!(est.raise_queue);
        assert_eq!(est.session.hybrid, label == "ikHybrid");
    }
    // The join PSK comes from the admission callback, after the payload named the invite.
    let est = run_transcript(
        "ikpsk2",
        &resp,
        &init,
        &v["ikpsk2"],
        &SessionPayload::join(s(&v, "inviteId"), "joiner"),
        PqMode::Off,
        |kind, p| {
            let Route::Join { invite } = route(kind, p, Facts::default()) else {
                panic!("join route")
            };
            assert_eq!(invite_id(ChannelTag::Release, &secret), invite);
            let psk = join_psk(
                ChannelTag::Release,
                &secret,
                &resp.node_id(),
                resp.noise_pub(),
            );
            assert_eq!(hex(psk.as_ref()), s(&v, "joinPsk"));
            Admit::accept_with_psk(psk.as_ref())
        },
    );
    assert_eq!(est.kind, KIND_JOIN);
}

#[test]
fn servicepair_json_through_the_responder() {
    let v = vector("servicepair.json");
    let node = identity(&v["node"]);
    let phone = identity(&v["phone"]);
    assert_eq!(node.node_id(), s(&v["node"], "nodeId"));
    assert_eq!(phone.noise_pub_b64(), s(&v["phone"], "noisePub"));
    let secret = unhex(s(&v, "secret"));
    let name = s(&v, "name");
    assert_eq!(
        service_invite_id(ChannelTag::Release, &secret),
        s(&v, "inviteId")
    );
    let est = run_transcript(
        "servicepair",
        &node,
        &phone,
        &v["transcript"],
        &SessionPayload::service_pair(s(&v, "inviteId"), name),
        PqMode::Off,
        |kind, p| {
            assert_eq!(route(kind, p, Facts::default()), Route::ServicePair);
            assert_eq!(p.invite.as_deref(), Some(s(&v, "inviteId")));
            let psk = service_psk(
                ChannelTag::Release,
                &secret,
                &node.node_id(),
                node.noise_pub(),
                name,
            );
            assert_eq!(hex(psk.as_ref()), s(&v, "psk"));
            Admit::accept_with_psk(psk.as_ref())
        },
    );
    let sas = pair_sas(&est.session.handshake_hash);
    assert_eq!(hex(&sas), s(&v, "sas"));
    assert_eq!(encode_b64url(&sas), s(&v, "sasText"));
    assert_eq!(pair_code(&sas), s(&v, "code"));
    for c in v["codes"].as_array().unwrap() {
        let mut full = unhex(s(c, "sasPrefix"));
        full.resize(32, 0);
        assert_eq!(pair_code(&full), s(c, "code"));
    }
}

#[test]
fn identity_and_relay_json() {
    let id = vector("identity.json");
    let node = identity(&id);
    assert_eq!(hex(node.sign_pub()), s(&id, "signPub"));
    assert_eq!(hex(node.noise_pub()), s(&id, "noisePub"));
    assert_eq!(node.node_id(), s(&id, "nodeId"));
    assert_eq!(node.fingerprint(), s(&id, "fingerprint"));

    let r = vector("relay.json");
    let relay_node = PenIdentity::from_seeds(unhex_32(s(&r, "signSeed")), [0x02; 32]).unwrap();
    assert_eq!(relay_node.node_id(), s(&r, "nodeId"));
    let challenge_bytes = unhex(s(&r, "challenge"));
    let answer = challenge::answer(&relay_node, s(&r, "relayOrigin"), &challenge_bytes).unwrap();
    assert_eq!(hex(&answer), s(&r, "answer"));
    assert_eq!(hex(&answer[32..]), s(&r, "signature"));
    assert!(challenge::verify(
        &answer,
        s(&r, "relayOrigin"),
        s(&r, "nodeId"),
        &challenge_bytes
    ));
    for o in r["origins"].as_array().unwrap() {
        assert_eq!(relay_origin(s(o, "url")).unwrap(), s(o, "origin"), "{o}");
    }
    for f in r["frames"].as_array().unwrap() {
        let frame = MuxFrame::decode(&unhex(s(f, "hex"))).unwrap();
        assert_eq!(u64::from(frame.frame_type), f["type"].as_u64().unwrap());
        assert_eq!(u64::from(frame.sid), f["sid"].as_u64().unwrap());
        assert_eq!(hex(&frame.payload), s(f, "payload"));
        assert_eq!(hex(&frame.encode()), s(f, "hex"));
    }
    for a in r["acks"].as_array().unwrap() {
        assert_eq!(parse_ack(s(a, "text")), a["value"].as_u64(), "{a}");
    }
}

#[test]
fn stream_json() {
    let v = vector("stream.json");
    assert_eq!(
        v["maxData"].as_u64(),
        Some(goat2_pen_proto::stream::MAX_STREAM_DATA as u64)
    );
    assert_eq!(
        v["window"].as_u64(),
        Some(goat2_pen_proto::stream::STREAM_WINDOW as u64)
    );
    assert_eq!(
        v["creditEvery"].as_u64(),
        Some(goat2_pen_proto::stream::CREDIT_EVERY as u64)
    );
    for r in v["records"].as_array().unwrap() {
        let rec = StreamRecord::decode(&unhex(s(r, "hex"))).unwrap();
        assert_eq!(
            hex(&rec.encode().unwrap()),
            s(r, "hex"),
            "{}",
            s(r, "meaning")
        );
    }
    for rej in v["reject"].as_array().unwrap() {
        let mut st = PenStreamState::default();
        let mut code = None;
        let fill_size = rej["fillSize"].as_u64().unwrap_or(0) as usize;
        for _ in 0..rej["fill"].as_u64().unwrap_or(0) {
            let mut rec = vec![0u8; 1 + fill_size];
            rec[0] = TYPE_DATA;
            if let Err(e) = st.on_recv_record(&rec) {
                code = Some(e.close_code());
                break;
            }
        }
        if code.is_none() {
            for r in rej["records"].as_array().unwrap() {
                if let Err(e) = st.on_recv_record(&unhex(r.as_str().unwrap())) {
                    code = Some(e.close_code());
                    break;
                }
            }
        }
        assert_eq!(
            code.map(u64::from),
            rej["code"].as_u64(),
            "{}",
            s(rej, "why")
        );
    }
}

#[test]
fn login_json() {
    let v = vector("login.json");
    let node = identity(&v["node"]);
    assert_eq!(node.sign_pub_b64(), s(&v["node"], "signPub"));
    assert_eq!(node.node_id(), s(&v["node"], "nodeId"));
    let key_pub = decode_key_32(s(&v["loginKey"], "pub")).unwrap();
    assert_eq!(login_kid(&key_pub), s(&v["loginKey"], "kid"));
    let proof = |name: &str, msg: Vec<u8>, want: &Value| {
        assert_eq!(hex(&msg), s(want, "message"), "{name} message");
        let sig = node.sign_ed25519(&msg).unwrap();
        assert_eq!(encode_b64url(&sig), s(want, "proof"), "{name} proof");
        verify_ed25519(node.sign_pub(), &msg, &sig).unwrap();
    };
    proof(
        "start",
        start_message(node.sign_pub(), node.noise_pub(), s(&v["start"], "name")),
        &v["start"],
    );
    proof(
        "poll",
        poll_message(s(&v["poll"], "deviceCode")),
        &v["poll"],
    );
    proof(
        "forget",
        forget_message(
            s(&v["forget"], "nodeId"),
            v["forget"]["ts"].as_u64().unwrap(),
        ),
        &v["forget"],
    );
    let a = Assertion::parse_b64(s(&v["assertion"], "body"), s(&v["assertion"], "sig")).unwrap();
    assert_eq!(a.body, s(&v["assertion"], "bodyJson").as_bytes());
    assert_eq!(a.hash(), s(&v["assertion"], "hash"));
    proof(
        "register",
        register_message(&a.body, s(&v["register"], "meshId")),
        &v["register"],
    );

    let key = LoginKey {
        kid: s(&v["loginKey"], "kid").into(),
        pub_b64: s(&v["loginKey"], "pub").into(),
    };
    for c in v["checks"].as_array().unwrap() {
        let ctx = &c["context"];
        assert_eq!(
            ctx["skew"].as_i64(),
            Some(goat2_pen_proto::login::ASSERTION_SKEW_SECS)
        );
        let result = Assertion::parse_b64(s(&c["assertion"], "body"), s(&c["assertion"], "sig"))
            .and_then(|a| {
                let binding = LoginBinding {
                    login_url: s(ctx, "iss").into(),
                    key: key.clone(),
                    sub: s(ctx, "sub").into(),
                    account_id: None,
                    provider: None,
                };
                a.check(&binding, ctx["now"].as_i64().unwrap())?;
                let sp = decode_key_32(s(ctx, "signPub")).unwrap();
                let np = decode_key_32(s(ctx, "noisePub")).unwrap();
                if a.for_keys(&sp, &np) {
                    Ok(())
                } else {
                    Err(LoginError::WrongAccount)
                }
            });
        assert_eq!(
            result.is_ok(),
            c["ok"].as_bool().unwrap(),
            "{}: {result:?}",
            s(c, "name")
        );
        match c["reason"].as_str() {
            Some("expired") => assert!(
                matches!(result, Err(LoginError::Expired)),
                "{}",
                s(c, "name")
            ),
            Some("not_yet_valid") => assert!(
                matches!(result, Err(LoginError::NotYetValid)),
                "{}",
                s(c, "name")
            ),
            _ => {}
        }
    }
}

#[test]
fn golden_pen_node_id_vectors_match_valid_node_id() {
    let golden: Value = serde_json::from_str(include_str!(
        "../../../packages/goat2-client/fixtures/golden/pen-node-id.json"
    ))
    .unwrap();
    let vectors = golden["vectors"].as_array().unwrap();
    assert!(vectors.len() > 10);
    for v in vectors {
        assert_eq!(
            valid_node_id(v["value"].as_str().unwrap()),
            v["valid"].as_bool().unwrap(),
            "{}",
            v["name"]
        );
    }
}
