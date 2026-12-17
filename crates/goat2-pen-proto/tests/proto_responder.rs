//! Lane P1-A responder vectors (\`pen/conformance-vectors/host/proto-responder.json\`, written by
//! \`proto_test.go\` \`TestProtoResponderVectors\`): Go's initiator makes message 1 under every PQ policy, kind and payload,
//! plus non-canonical payloads and mutations, and Go's \`session.Respond\` answers it under a PQ policy and an admission
//! decision. The Rust responder must close with the same code, send a message 2 exactly when Go does and of the same
//! length (which tells the classical, rekey-echo and hybrid answers apart).
//!
//! The only allowed differences are the non-canonical payloads of blueprint X-1 (devlog P1-A-D3). The facade's
//! `SessionPayload` decodes message 1 with serde (exact member names, an error on a repeated member, typed ranges, no
//! `assertion` or `tempWebGrant`), Go with `encoding/json` (names matched case-insensitively, the last repeated member
//! wins, `assertion` and `tempWebGrant` decoded and checked). That splits into two lists, both pinned here:
//! [`RUST_REFUSES`] (Rust closes 4400, Go decodes) and [`RUST_ANSWERS`] (Rust reaches admission with the payload's
//! exact-name members, Go closes 4400). No canonical payload differs, and the node never runs this responder before X-1
//! gives the facade the raw line (devlog Open Gaps 1).

use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::noise::PqMode;
use goat2_pen_proto::responder::{Admit, ResponderPolicy, read_message1};
use goat2_pen_proto::wire::{ChannelTag, close_code};
use serde_json::Value;

const VECTORS: &str = include_str!("../../../pen/conformance-vectors/host/proto-responder.json");

/// Payloads Go's `encoding/json` reads and the facade's `SessionPayload` refuses: Rust closes 4400 (fail closed).
const RUST_REFUSES: &[&str] = &[
    r#"raw 0 {"v":1,"Stream":"tcp","port":22}"#,
    r#"raw 1 {"v":1,"stream":"tcp","port":22,"stream":"mesh"}"#,
    r#"raw 2 {"v":1,"stream":"tcp","port":70000}"#,
    r#"raw 3 {"v":1,"stream":"tcp","port":-1}"#,
    r#"raw 5 {"v":1,"port":22}"#,
    r#"raw 6 {"v":1,"stream":null}"#,
    r#"raw 16 {"v":1,"stream":"service","name":"goat2","refusal":1,"name":null}"#,
];

/// Payloads Go refuses (4400) and Rust takes to admission with their exact-name members: a case-variant member Go reads
/// last (`V`, `Port`), or an `assertion` / `tempWebGrant` Go fails to decode, which the facade drops. Each grants
/// nothing a canonical payload with the same exact-name members would not.
const RUST_ANSWERS: &[&str] = &[
    r#"raw 20 {"v":1,"stream":"mesh","V":2}"#,
    r#"raw 23 {"v":1,"stream":"mesh","assertion":5}"#,
    r#"raw 24 {"v":1,"stream":"mesh","assertion":{"body":"!","sig":"!"}}"#,
    r#"raw 25 {"v":1,"stream":"mesh","tempWebGrant":"x"}"#,
    r#"raw 26 {"v":1,"stream":"mesh","Port":"22"}"#,
];

/// Payloads both sides admit but route on a different stream: Go reads the case-variant `stream` member last, Rust only
/// the exact-name one. `(case, Go's stream, Rust's stream)`.
const ROUTES_DIFFERENTLY: &[(&str, &str, &str)] = &[
    (
        r#"raw 21 {"v":1,"stream":"mesh","Stream":"tcp","port":22}"#,
        "tcp",
        "mesh",
    ),
    (
        r#"raw 22 {"v":1,"stream":"mesh","STREAM":"nope"}"#,
        "nope",
        "mesh",
    ),
];

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex"))
        .collect()
}

fn mode(s: &str) -> PqMode {
    match s {
        "prefer" => PqMode::Prefer,
        "require" => PqMode::Require,
        "off" => PqMode::Off,
        other => panic!("pq {other}"),
    }
}

/// What a responder did: its close code (0 when it answered and waited) and the length of the message 2 it sent.
/// What a responder did: its close code (0 when it answered and waited), the length of the message 2 it sent, and the
/// stream it decided admission on (None when it never reached admission).
fn rust_outcome(
    node: &PenIdentity,
    case: &Value,
    psk: &[u8],
) -> ((u64, Option<usize>), Option<String>) {
    let policy = ResponderPolicy {
        channel: ChannelTag::Release,
        node_id: node.node_id(),
        pq: mode(case["pq"].as_str().unwrap()),
    };
    let m1 = match read_message1(&policy, node, &unhex(case["message1"].as_str().unwrap())) {
        Ok(m1) => m1,
        Err(close) => {
            return (
                (u64::from(close.code), close.message2.map(|m| m.len())),
                None,
            );
        }
    };
    let stream = Some(m1.payload().stream.clone());
    let decision = match case["admit"].as_str().unwrap() {
        "accept" => Admit::Accept { psk: None },
        "psk" => Admit::accept_with_psk(psk),
        "shortpsk" => Admit::accept_with_psk(&psk[..31]),
        "refuse" => Admit::Refuse { code: 0 },
        "caps" => Admit::Refuse {
            code: close_code::CAPS,
        },
        other => Admit::Explain {
            reason: other.strip_prefix("explain:").expect("decision").into(),
        },
    };
    let outcome = match m1.answer(node, decision) {
        Ok(answer) => (0, Some(answer.message2.len())),
        Err(close) => (u64::from(close.code), close.message2.map(|m| m.len())),
    };
    (outcome, stream)
}

#[test]
fn rust_responder_answers_go_message_1_as_go_does() {
    let v: Value = serde_json::from_str(VECTORS).expect("proto-responder.json");
    let node = PenIdentity::from_seeds(
        unhex(v["node"]["signSeed"].as_str().unwrap())
            .try_into()
            .unwrap(),
        unhex(v["node"]["noisePriv"].as_str().unwrap())
            .try_into()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(node.node_id(), v["node"]["nodeId"].as_str().unwrap());
    let psk = unhex(v["psk"].as_str().unwrap());
    let cases = v["cases"].as_array().unwrap();
    assert!(cases.len() >= 150, "{} cases", cases.len());
    let (mut refuses, mut answers, mut other) = (Vec::new(), Vec::new(), Vec::new());
    let mut routes = Vec::new();
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let go = (
            case["close"].as_u64().unwrap(),
            case["message2"]
                .as_bool()
                .unwrap()
                .then(|| case["message2Len"].as_u64().unwrap() as usize),
        );
        let (rust, rust_stream) = rust_outcome(&node, case, &psk);
        let go_stream = case["admitted"]
            .as_bool()
            .unwrap()
            .then(|| case["admitStream"].as_str().unwrap_or_default().to_owned());
        if let (Some(g), Some(r)) = (&go_stream, &rust_stream)
            && g != r
        {
            routes.push((name, g.clone(), r.clone()));
        }
        if rust == go {
            continue;
        }
        let canonical = case["canonical"].as_bool().unwrap();
        if !canonical && rust == (u64::from(close_code::CRYPTO), None) {
            refuses.push(name);
        } else if !canonical && go == (u64::from(close_code::CRYPTO), None) && rust.0 == 0 {
            answers.push(name);
        } else {
            other.push(format!("{name}: Rust {rust:?}, Go {go:?}"));
        }
    }
    assert!(other.is_empty(), "unexplained differences: {other:#?}");
    let want_routes: Vec<_> = ROUTES_DIFFERENTLY
        .iter()
        .map(|(n, g, r)| (*n, (*g).to_owned(), (*r).to_owned()))
        .collect();
    assert_eq!(
        routes, want_routes,
        "payloads both admit on different streams"
    );
    assert_eq!(
        refuses, RUST_REFUSES,
        "payloads Rust refuses and Go decodes"
    );
    assert_eq!(
        answers, RUST_ANSWERS,
        "payloads Rust answers and Go refuses"
    );
}
