//! v1 packages/pen-protocol/src/service.test.ts @ 916b5ccc1b2 over pen/protocol/vectors/service.json.

use super::*;
use crate::pen::{PenChannel, ServiceKey, decode_key32};

pub(crate) const VECTORS: &str = include_str!("../../../../pen/protocol/vectors/service.json");

pub(crate) fn vectors() -> serde_json::Value {
    serde_json::from_str(VECTORS).unwrap()
}

pub(crate) fn k(v: &serde_json::Value, name: &str) -> [u8; 32] {
    decode_key32(v[name].as_str().unwrap()).unwrap()
}

fn line(v: &serde_json::Value) -> &[u8] {
    v.as_str().unwrap().as_bytes()
}

fn with_pin<R>(channel: PenChannel, f: impl FnOnce(&ServicePin<'_>) -> R) -> R {
    let v = vectors();
    let key = ServiceKey::from_bytes(k(&v, "key"));
    let pin = ServicePin {
        channel,
        key: &key,
        name: v["name"].as_str().unwrap(),
        nd: k(&v, "nd"),
        ng: k(&v, "ng"),
        mesh: v["mesh"].as_str().unwrap(),
        self_id: v["self"].as_str().unwrap(),
    };
    f(&pin)
}

#[test]
fn reads_line1_answers_line2_and_verifies_line3_exactly_as_the_vectors() {
    let v = vectors();
    assert_eq!(parse_service_hello(line(&v["line1"])).unwrap(), k(&v, "nd"));
    with_pin(PenChannel::Release, |pin| {
        let answer = service_answer(pin.channel, pin.key, pin.name, &pin.nd, &pin.ng);
        assert_eq!(answer, line(&v["line2"]));
        let id = verify_service_identity(line(&v["line3"]), pin).unwrap();
        let c = &v["caller"];
        assert_eq!(id.caller.node_id, c["nodeId"].as_str().unwrap());
        assert_eq!(id.caller.sign_pub, c["signPub"].as_str().unwrap());
        assert_eq!(id.caller.noise_pub, c["noisePub"].as_str().unwrap());
        assert_eq!(id.caller.name, c["name"].as_str().unwrap());
        assert_eq!(id.stream, "goat");
    });
}

#[test]
fn every_malformed_line1_is_refused() {
    for r in vectors()["rejectLine1"].as_array().unwrap() {
        assert!(
            parse_service_hello(line(&r["line"])).is_err(),
            "{}",
            r["why"]
        );
    }
}

#[test]
fn every_malformed_or_misdirected_line3_and_every_client_or_pairing_line_is_refused() {
    let v = vectors();
    with_pin(PenChannel::Release, |pin| {
        for r in v["rejectLine3"].as_array().unwrap() {
            assert!(
                verify_service_identity(line(&r["line"]), pin).is_err(),
                "{}",
                r["why"]
            );
        }
        // a member-only reader, as v1 (servicePair.test.ts:223-224)
        assert!(verify_service_identity(line(&v["clientLine3"]), pin).is_err());
        assert!(verify_service_identity(line(&v["pairingLine3"]), pin).is_err());
    });
}

#[test]
fn the_dev_channel_neither_answers_nor_accepts_the_release_proof() {
    let v = vectors();
    with_pin(PenChannel::Dev, |pin| {
        let answer = service_answer(pin.channel, pin.key, pin.name, &pin.nd, &pin.ng);
        assert_ne!(answer, line(&v["line2"]));
        assert_eq!(
            verify_service_identity(line(&v["line3"]), pin),
            Err(ServiceLineError::WrongProof)
        );
    });
}

#[test]
fn errors_name_the_rule_never_the_line() {
    let v = vectors();
    with_pin(PenChannel::Release, |pin| {
        let bad = v["rejectLine3"][0]["line"].as_str().unwrap();
        let e = verify_service_identity(bad.as_bytes(), pin).unwrap_err();
        let shown = format!("{e} {e:?}");
        assert!(
            !shown.contains(&bad[bad.len() - 44..bad.len() - 1]),
            "{shown}"
        );
    });
}
