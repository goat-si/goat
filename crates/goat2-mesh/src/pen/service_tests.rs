//! v1 packages/pen-protocol/src/service.test.ts @ 916b5ccc1b2 over pen/protocol/vectors/service.json.

use super::*;
use crate::pen::{PenChannel, ServiceKey, decode_key32};

const M: &str = "mmmmmmmmmmmmmmmmmmmmmmmmmm";
const S: &str = "ssssssssssssssssssssssssss";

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
fn each_channel_proves_its_own_go_vector_and_refuses_the_others() {
    // vectors/service-dev.json comes from a Dev build of the Go node (scripts/gen-dev-service-vector.sh)
    let dev: serde_json::Value =
        serde_json::from_str(include_str!("vectors/service-dev.json")).unwrap();
    let release = vectors();
    let key = ServiceKey::from_bytes(k(&dev, "key"));
    let pin = |channel, v: &serde_json::Value| ServicePin {
        channel,
        key: &key,
        name: "goat2",
        nd: k(v, "nd"),
        ng: k(v, "ng"),
        mesh: M,
        self_id: S,
    };
    let dev_pin = pin(PenChannel::Dev, &dev);
    assert_eq!(
        parse_service_hello(line(&dev["line1"])).unwrap(),
        dev_pin.nd
    );
    assert_eq!(
        service_answer(PenChannel::Dev, &key, "goat2", &dev_pin.nd, &dev_pin.ng),
        line(&dev["line2"])
    );
    let id = verify_service_identity(line(&dev["line3"]), &dev_pin).unwrap();
    assert_eq!(
        (id.caller.name.as_str(), id.stream.as_str()),
        ("caller-1", "goat2")
    );
    // the release program answers differently and refuses the Dev node's line 3, and the other way round
    let release_pin = pin(PenChannel::Release, &dev);
    assert_ne!(
        service_answer(PenChannel::Release, &key, "goat2", &dev_pin.nd, &dev_pin.ng),
        line(&dev["line2"])
    );
    assert_eq!(
        verify_service_identity(line(&dev["line3"]), &release_pin),
        Err(ServiceLineError::WrongProof)
    );
    with_pin(PenChannel::Dev, |p| {
        assert_ne!(
            service_answer(p.channel, p.key, p.name, &p.nd, &p.ng),
            line(&release["line2"])
        );
        assert_eq!(
            verify_service_identity(line(&release["line3"]), p),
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
