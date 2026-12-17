//! Lane P1-A codec vectors written by Go (\`pen/conformance-vectors/host/proto_test.go\`): the PQ policy
//! (\`proto-pq.json\`: \`session.ParsePQMode\`, \`cli.SavedPQRequire\`), \`identity.json\` loading (\`proto-identity.json\`:
//! \`state.Store.LoadIdentity\`) and the uplink challenge answers and renewal strings (\`proto-challenge.json\`:
//! \`relay.AnswerChallenge\`, \`wire.AuthRefresh*\`).

use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::node_identity::{self, IdentityFileError};
use goat2_pen_proto::noise::PqMode;
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_proto::{challenge, pq, renewal};
use serde_json::Value;

fn vectors(text: &str) -> Value {
    serde_json::from_str(text).expect("vector JSON")
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex"))
        .collect()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_else(|| panic!("{k} in {v}"))
}

#[test]
fn pq_policy_matches_go() {
    let v = vectors(include_str!(
        "../../../pen/conformance-vectors/host/proto-pq.json"
    ));
    assert_eq!(s(&v, "env"), pq::env_name(ChannelTag::Release));
    assert_eq!(unhex(s(&v, "savedContents")), pq::MARKER_CONTENTS);
    assert_eq!(s(&v, "requireNote"), pq::REQUIRE_NOTE);
    assert_eq!(v["absentMarker"].as_bool(), Some(pq::marker_requires(None)));
    let values = v["values"].as_array().unwrap();
    assert!(values.len() >= 30);
    for row in values {
        let raw = unhex(s(row, "valueHex"));
        let got = pq::parse_env(&raw);
        assert_eq!(pq::as_str(got.mode), s(row, "mode"), "{raw:?}");
        assert_eq!(got.unknown.is_some(), row.get("error").is_some(), "{raw:?}");
        if let Some(unknown) = &got.unknown {
            assert_eq!(unknown, &raw);
            assert_eq!(
                pq::unknown_value_message(ChannelTag::Release, unknown),
                s(row, "error"),
                "{raw:?}"
            );
        }
    }
    for row in v["markers"].as_array().unwrap() {
        let contents = unhex(s(row, "contentsHex"));
        assert_eq!(
            pq::marker_requires(Some(&contents)),
            row["require"].as_bool().unwrap(),
            "{contents:?}"
        );
        // The marker applies to \`up\` exactly when the variable is unset or empty.
        let want = if row["require"].as_bool().unwrap() {
            PqMode::Require
        } else {
            PqMode::Prefer
        };
        assert_eq!(pq::up_policy(None, false, Some(&contents)).mode, want);
        assert_eq!(
            pq::up_policy(Some(b"off"), false, Some(&contents)).mode,
            PqMode::Off
        );
    }
}

#[test]
fn identity_file_matches_go() {
    let v = vectors(include_str!(
        "../../../pen/conformance-vectors/host/proto-identity.json"
    ));
    let cases = v["cases"].as_array().unwrap();
    assert!(cases.len() >= 20);
    for row in cases {
        let body = unhex(s(row, "bodyHex"));
        let got = node_identity::decode(&body);
        match (row.get("nodeId"), row.get("error").and_then(Value::as_str)) {
            (Some(id), None) => {
                let loaded =
                    got.unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&body)));
                assert_eq!(Some(loaded.node_id().as_str()), id.as_str());
                assert_eq!(
                    loaded.noise_pub_b64(),
                    s(row, "noisePub"),
                    "{}",
                    String::from_utf8_lossy(&body)
                );
            }
            (None, Some(err)) => {
                let want = match err {
                    "json" => IdentityFileError::Json,
                    "corrupt" => IdentityFileError::Corrupt,
                    "badKeyLength" => IdentityFileError::BadKeyLength,
                    other => panic!("error class {other}"),
                };
                assert_eq!(got.err(), Some(want), "{}", String::from_utf8_lossy(&body));
            }
            _ => panic!("row {row}"),
        }
    }
}

#[test]
fn challenge_answers_and_renewal_strings_match_go() {
    let v = vectors(include_str!(
        "../../../pen/conformance-vectors/host/proto-challenge.json"
    ));
    for row in v["cases"].as_array().unwrap() {
        let id = PenIdentity::from_seeds(unhex(s(row, "signSeed")).try_into().unwrap(), [0x02; 32])
            .unwrap();
        assert_eq!(id.node_id(), s(row, "nodeId"));
        let c = unhex(s(row, "challenge"));
        let answer = challenge::answer(&id, s(row, "relayOrigin"), &c).unwrap();
        assert_eq!(hex(&answer), s(row, "answer"));
        assert!(challenge::verify(
            &answer,
            s(row, "relayOrigin"),
            s(row, "nodeId"),
            &c
        ));
    }
    let r = &v["renewal"];
    assert_eq!(s(r, "cap"), renewal::CAP);
    assert_eq!(s(r, "prefix"), renewal::PREFIX);
    assert_eq!(s(r, "ok"), renewal::OK_PREFIX);
    assert_eq!(s(r, "no"), renewal::NO_PREFIX);
}
