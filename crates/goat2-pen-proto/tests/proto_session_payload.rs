//! X-2: message 1's client credentials, `assertion` and `tempWebGrant` (`pen/internal/session/session.go:62-67`).
//!
//! `vectors/session-payload-credentials.json` holds what Go's `session.Payload` does with them: the bytes
//! `EncodePayload` writes (member order, base64url, `omitempty`) and, for each decoded input, whether
//! `encoding/json` accepts it and what the accepted payload writes back. `SessionPayload` must agree on every case.
//! Go's mutual-exclusion rule between the two (`pen/internal/daemon/clients.go:160-163`) is an admission rule:
//! both decode, and [`SessionPayload::client_credential`] reports the conflict.
//!
//! One difference is pinned ([`CASE_VARIANT`]): Go matches member names case-insensitively, `SessionPayload` (all of
//! message 1, devlog P1-A-D3) exactly, so a case-variant grant member is ignored here and keeps its zero value.

use goat2_pen_proto::noise::{
    ClientCredential, ConflictingCredentials, SessionPayload, encode_payload_line,
};
use serde_json::Value;

const VECTORS: &str = include_str!("vectors/session-payload-credentials.json");

/// The case Go reads with a case-insensitive member name: Go's grant has `grantId` "x", Rust's an empty one, which
/// admission refuses (fail closed).
const CASE_VARIANT: &str = "decode grant case variant member";

/// Inputs Go decodes and Rust refuses (the payload closes 4400; fail closed), in vector order: Go's base64url reader
/// skips CR/LF and ignores nonzero tail bits where the shared `identity::decode_b64url` refuses them; Go reads `-0` as
/// an integer where serde reads a float; Go's `strictjson` takes a stray `}` after the body's object; Go turns a lone
/// UTF-16 surrogate escape into U+FFFD where serde refuses it.
const RUST_REFUSES: &[&str] = &[
    "decode assertion sig newline",
    "decode assertion sig nonzero tail bits",
    "decode assertion body negative zero",
    "decode assertion body trailing closer",
    "decode assertion body lone surrogate",
    "decode grant lone surrogate",
    "decode grant negative zero v",
];

/// Go writes `<`, `>`, `&`, U+2028 and U+2029 escaped, serde as they are: `(case, Go's spelling, Rust's)`. A
/// node never admits a grant through the length check (`goat2-pen-node` `respond::canonical`), and a phone or browser
/// never writes these escapes.
const GO_ESCAPES: &[(&str, &str, &str)] = &[
    ("decode grant html", r"\u003ca\u0026b\u003e", "<a&b>"),
    ("decode grant line separator", r"a\u2028b", "a\u{2028}b"),
];

fn cases() -> Vec<Value> {
    let v: Value = serde_json::from_str(VECTORS).expect("vectors");
    v["cases"].as_array().expect("cases").clone()
}

fn case(name: &str) -> Value {
    cases()
        .into_iter()
        .find(|c| c["name"] == name)
        .unwrap_or_else(|| panic!("no case {name}"))
}

fn decode(line: &str) -> Result<SessionPayload, serde_json::Error> {
    serde_json::from_str(line.trim_end_matches('\n'))
}

/// Go's `json.Marshal` of the payload plus the newline; `EncodePayload` adds only the 2048-byte cap.
fn write_back(p: &SessionPayload) -> String {
    let mut s = serde_json::to_string(p).expect("encode");
    s.push('\n');
    s
}

#[test]
fn go_vectors_cover_both_directions() {
    let all = cases();
    assert_eq!(all.len(), 73);
    let rejected = all.iter().filter(|c| c["ok"] == false).count();
    assert_eq!(rejected, 35, "Go rejects 35 inputs");
}

#[test]
fn rust_writes_go_encoded_payloads_byte_for_byte() {
    for c in cases()
        .iter()
        .filter(|c| c["name"].as_str().unwrap().starts_with("encode "))
    {
        let name = c["name"].as_str().unwrap();
        let go = c["out"].as_str().unwrap();
        let p = decode(go).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(p.assertion.is_some(), c["assertion"] == true, "{name}");
        assert_eq!(
            p.temp_web_grant.is_some(),
            c["tempWebGrant"] == true,
            "{name}"
        );
        let line = encode_payload_line(&p).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(String::from_utf8(line).unwrap(), go, "{name}");
    }
}

#[test]
fn rust_decodes_exactly_what_go_decodes() {
    let mut checked = 0;
    let mut refused = Vec::new();
    let all = cases();
    for c in all
        .iter()
        .filter(|c| c["name"].as_str().unwrap().starts_with("decode "))
    {
        let name = c["name"].as_str().unwrap();
        let input = c["input"].as_str().unwrap();
        match (decode(input), c["ok"].as_bool().unwrap()) {
            (Ok(p), true) if name == CASE_VARIANT => {
                let go = c["out"].as_str().unwrap();
                assert!(go.contains(r#""grantId":"x""#), "{go}");
                assert_eq!(
                    write_back(&p),
                    go.replace(r#""grantId":"x""#, r#""grantId":"""#)
                );
            }
            (Ok(p), true) => {
                assert_eq!(p.assertion.is_some(), c["assertion"] == true, "{name}");
                assert_eq!(
                    p.temp_web_grant.is_some(),
                    c["tempWebGrant"] == true,
                    "{name}"
                );
                let go = c["out"].as_str().unwrap();
                if let Some((_, escaped, raw)) = GO_ESCAPES.iter().find(|(n, ..)| *n == name) {
                    assert!(go.contains(escaped), "{name}: {go}");
                    assert_eq!(write_back(&p), go.replace(escaped, raw), "{name}");
                } else {
                    assert_eq!(write_back(&p), go, "{name}");
                }
            }
            (Err(_), false) => {}
            (Ok(p), false) => panic!("{name}: Go rejects, Rust decoded {p:?}"),
            (Err(_), true) if RUST_REFUSES.contains(&name) => refused.push(name),
            (Err(e), true) => panic!("{name}: Go decodes, Rust rejected: {e}"),
        }
        checked += 1;
    }
    assert_eq!(checked, 68);
    assert_eq!(refused, RUST_REFUSES, "inputs Go decodes and Rust refuses");
}

#[test]
fn grant_keeps_the_last_of_a_repeated_member() {
    let p = decode(
        case("decode grant repeated member")["input"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(p.temp_web_grant.unwrap().grant_id, "b");
}

#[test]
fn credentials_are_mutually_exclusive_at_admission() {
    let both = decode(case("decode both members")["input"].as_str().unwrap()).unwrap();
    assert!(both.assertion.is_some() && both.temp_web_grant.is_some());
    assert_eq!(both.client_credential().err(), Some(ConflictingCredentials));
    let grant_first = decode(
        case("decode both with grant first")["input"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        grant_first.client_credential().err(),
        Some(ConflictingCredentials)
    );

    let a = decode(case("encode assertion")["out"].as_str().unwrap()).unwrap();
    let Ok(Some(ClientCredential::Assertion(got))) = a.client_credential() else {
        panic!("assertion credential");
    };
    assert_eq!(got.claims.email, "a@example.com");
    assert_eq!(got.sig, [7u8; 64]);

    let g = decode(case("encode grant")["out"].as_str().unwrap()).unwrap();
    let Ok(Some(ClientCredential::TempWebGrant(got))) = g.client_credential() else {
        panic!("grant credential");
    };
    assert_eq!(got.grant_id, "g1");
    assert_eq!(got.expires_at_ms, 1_700_000_600_000);
    assert_eq!(got.browser_label, "Firefox on Linux");

    for name in [
        "decode both null",
        "decode assertion null",
        "decode grant null",
    ] {
        let p = decode(case(name)["input"].as_str().unwrap()).unwrap();
        assert!(matches!(p.client_credential(), Ok(None)), "{name}");
    }
    assert!(matches!(
        SessionPayload::service("goat2", true).client_credential(),
        Ok(None)
    ));
}

#[test]
fn debug_never_prints_a_credential() {
    let p = decode(case("encode both")["out"].as_str().unwrap()).unwrap();
    let shown = format!("{p:?}");
    for secret in ["a@example.com", "eyJ2Ijox", "BwcHBwcH", "s1", "nn", "acc1"] {
        assert!(!shown.contains(secret), "{secret} in {shown}");
    }
    assert!(shown.contains("assertion: Some(<redacted>)"), "{shown}");
    assert!(
        shown.contains("temp_web_grant: Some(<redacted>)"),
        "{shown}"
    );
    // the credentials' own Debug, for code that logs them directly
    let direct = format!("{:?} {:?}", p.assertion.unwrap(), p.temp_web_grant.unwrap());
    for secret in [
        "a@example.com",
        "eyJ2Ijox",
        "BwcHBwcH",
        "AQEBAQEB",
        "AgICAgIC",
        "\"s1\"",
        "\"nn\"",
    ] {
        assert!(!direct.contains(secret), "{secret} in {direct}");
    }
    assert!(direct.contains("kid: \"k1\""), "{direct}");
}
