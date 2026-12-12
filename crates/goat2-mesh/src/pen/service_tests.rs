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
        let caller = id.caller().unwrap();
        assert_eq!(caller.node_id, c["nodeId"].as_str().unwrap());
        assert_eq!(caller.sign_pub, c["signPub"].as_str().unwrap());
        assert_eq!(caller.noise_pub, c["noisePub"].as_str().unwrap());
        assert_eq!(caller.name, c["name"].as_str().unwrap());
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
fn every_malformed_or_misdirected_line3_is_refused() {
    let v = vectors();
    with_pin(PenChannel::Release, |pin| {
        for set in ["rejectLine3", "rejectClientLine3", "rejectPairingLine3"] {
            for r in v[set].as_array().unwrap() {
                // two lines are refused only by a member-only (v1.2) reader; this one reads all three forms
                // (the client and pairing lines they hold are verified below)
                if r["why"]
                    .as_str()
                    .unwrap()
                    .contains("member-only (v1.2) reader")
                {
                    assert!(verify_service_identity(line(&r["line"]), pin).is_ok());
                    continue;
                }
                assert!(
                    verify_service_identity(line(&r["line"]), pin).is_err(),
                    "{set}: {}",
                    r["why"]
                );
            }
        }
    });
}

/// The client and pairing forms of line 3 (CONTRACT.md "Identity line forms"), exactly as the Go node writes them
/// (vectors/service.json clientLine3 and pairingLine3): a listed phone and a phone pairing on a service invite.
/// Their malformed variants (both forms in one line, a missing or unknown member, a short sas or invite id) are the
/// rejectClientLine3 and rejectPairingLine3 sets above.
#[test]
fn the_client_and_pairing_forms_verify_exactly_as_the_vectors() {
    let v = vectors();
    with_pin(PenChannel::Release, |pin| {
        let id = verify_service_identity(line(&v["clientLine3"]), pin).unwrap();
        let c = &v["client"];
        assert_eq!(
            id.from,
            ServiceFrom::Client(ServiceClient {
                id: c["id"].as_str().unwrap().into(),
                noise_pub: c["noisePub"].as_str().unwrap().into(),
                account_verified: false,
            })
        );
        assert_eq!(id.caller(), None, "a phone is not a member");
        assert_eq!(
            id.cap_key(),
            format!("client:{}", c["id"].as_str().unwrap())
        );
        let id = verify_service_identity(line(&v["pairingLine3"]), pin).unwrap();
        let p = &v["pairing"];
        assert_eq!(
            id.from,
            ServiceFrom::Pairing(ServicePairing {
                invite: p["invite"].as_str().unwrap().into(),
                noise_pub: p["noisePub"].as_str().unwrap().into(),
                sas: p["sas"].as_str().unwrap().into(),
            })
        );
        assert_eq!(id.caller(), None);
        // a client id and a member node id share an alphabet; their caps never share a key
        let member = verify_service_identity(line(&v["line3"]), pin).unwrap();
        assert!(!member.cap_key().starts_with("client:"));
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
        (id.caller().unwrap().name.as_str(), id.stream.as_str()),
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

#[test]
fn account_verified_client_line_parses_and_rejects_malformed_variants() {
    let key = ServiceKey::from_bytes([0x5a; 32]);
    let nd = [0x11; 32];
    let ng = [0x22; 32];
    let mesh = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
    let self_id = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
    let noise_pub = encode_key32(&[0x33; 32]);
    let pin = ServicePin {
        channel: PenChannel::Release,
        key: &key,
        name: "goat2",
        nd,
        ng,
        mesh,
        self_id,
    };
    let sign_line = |j: &str| -> Vec<u8> {
        let label = format!("{}-svc/1 pen", pin.channel.proto());
        let b: [u8; 32] = mac(pin.key, &label, &[&pin.nd, &pin.ng, j.as_bytes()])
            .finalize()
            .into_bytes()
            .into();
        format!("{j} {}\n", encode_key32(&b)).into_bytes()
    };

    let valid_j = format!(
        r#"{{"v":1,"mesh":"{mesh}","self":"{self_id}","client":{{"id":"web-acct:0123456789abcdef","noisePub":"{noise_pub}","accountVerified":true}},"stream":"goat2"}}"#
    );
    let parsed = verify_service_identity(&sign_line(&valid_j), &pin).unwrap();
    assert_eq!(
        parsed.from,
        ServiceFrom::Client(ServiceClient {
            id: "web-acct:0123456789abcdef".into(),
            noise_pub: noise_pub.clone(),
            account_verified: true,
        })
    );

    // Non-canonical variants must be rejected: accountVerified:false, regular base32 id with accountVerified:true,
    // web-acct id without accountVerified:true, or uppercase hex in web-acct id.
    for bad_j in [
        format!(
            r#"{{"v":1,"mesh":"{mesh}","self":"{self_id}","client":{{"id":"web-acct:0123456789abcdef","noisePub":"{noise_pub}","accountVerified":false}},"stream":"goat2"}}"#
        ),
        format!(
            r#"{{"v":1,"mesh":"{mesh}","self":"{self_id}","client":{{"id":"cccccccccccccccccccccccccc","noisePub":"{noise_pub}","accountVerified":true}},"stream":"goat2"}}"#
        ),
        format!(
            r#"{{"v":1,"mesh":"{mesh}","self":"{self_id}","client":{{"id":"web-acct:0123456789abcdef","noisePub":"{noise_pub}"}},"stream":"goat2"}}"#
        ),
        format!(
            r#"{{"v":1,"mesh":"{mesh}","self":"{self_id}","client":{{"id":"web-acct:0123456789ABCDEF","noisePub":"{noise_pub}","accountVerified":true}},"stream":"goat2"}}"#
        ),
    ] {
        assert_eq!(
            verify_service_identity(&sign_line(&bad_j), &pin),
            Err(ServiceLineError::NotCanonical),
            "expected NotCanonical for {bad_j}"
        );
    }
}

#[test]
fn temporary_web_v2_identity_line_is_canonical_and_fail_closed() {
    let key = ServiceKey::from_bytes([0x5a; 32]);
    let nd = [0x11; 32];
    let ng = [0x22; 32];
    let mesh = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
    let self_id = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
    let approver_phone = "cccccccccccccccccccccccccc";
    let noise_pub = encode_key32(&[0x44; 32]);
    let pin = ServicePin {
        channel: PenChannel::Release,
        key: &key,
        name: "goat2",
        nd,
        ng,
        mesh,
        self_id,
    };
    let sign_line = |j: &str| -> Vec<u8> {
        let label = format!("{}-svc/1 pen", pin.channel.proto());
        let b: [u8; 32] = mac(pin.key, &label, &[&pin.nd, &pin.ng, j.as_bytes()])
            .finalize()
            .into_bytes()
            .into();
        format!("{j} {}\n", encode_key32(&b)).into_bytes()
    };

    let valid_j = format!(
        r#"{{"v":2,"mesh":"{mesh}","self":"{self_id}","tempWeb":{{"sessionId":"tws_0123456789abcdef","noisePub":"{noise_pub}","origin":"https://app.trygoat.ai","expiresAtMs":1770007200000,"idleTimeoutMs":1800000,"approverPhoneId":"{approver_phone}"}},"stream":"goat2"}}"#
    );
    let parsed = verify_service_identity(&sign_line(&valid_j), &pin).unwrap();
    assert_eq!(
        parsed.from,
        ServiceFrom::TemporaryWeb(ServiceTempWeb {
            session_id: "tws_0123456789abcdef".into(),
            noise_pub: noise_pub.clone(),
            origin: "https://app.trygoat.ai".into(),
            approver_phone_id: approver_phone.into(),
            expires_at_ms: 1_770_007_200_000,
            idle_timeout_ms: 1_800_000,
        })
    );

    // Every malformed, mixed-discriminator, wrong-version, reordered, or non-https-origin line MUST fail closed.
    for bad_j in [
        // v:1 with tempWeb must be rejected (no downgrade / confusion)
        format!(
            r#"{{"v":1,"mesh":"{mesh}","self":"{self_id}","tempWeb":{{"sessionId":"tws_0123456789abcdef","noisePub":"{noise_pub}","origin":"https://app.trygoat.ai","expiresAtMs":1770007200000,"idleTimeoutMs":1800000,"approverPhoneId":"{approver_phone}"}},"stream":"goat2"}}"#
        ),
        // v:2 with client must be rejected (mutually exclusive discriminators)
        format!(
            r#"{{"v":2,"mesh":"{mesh}","self":"{self_id}","client":{{"id":"{approver_phone}","noisePub":"{noise_pub}"}},"stream":"goat2"}}"#
        ),
        // non-canonical field order
        format!(
            r#"{{"v":2,"mesh":"{mesh}","self":"{self_id}","tempWeb":{{"sessionId":"tws_0123456789abcdef","noisePub":"{noise_pub}","origin":"https://app.trygoat.ai","approverPhoneId":"{approver_phone}","expiresAtMs":1770007200000,"idleTimeoutMs":1800000}},"stream":"goat2"}}"#
        ),
        // unknown version v:3
        format!(
            r#"{{"v":3,"mesh":"{mesh}","self":"{self_id}","tempWeb":{{"sessionId":"tws_0123456789abcdef","noisePub":"{noise_pub}","origin":"https://app.trygoat.ai","expiresAtMs":1770007200000,"idleTimeoutMs":1800000,"approverPhoneId":"{approver_phone}"}},"stream":"goat2"}}"#
        ),
        // non-HTTPS origin
        format!(
            r#"{{"v":2,"mesh":"{mesh}","self":"{self_id}","tempWeb":{{"sessionId":"tws_0123456789abcdef","noisePub":"{noise_pub}","origin":"http://app.trygoat.ai","expiresAtMs":1770007200000,"idleTimeoutMs":1800000,"approverPhoneId":"{approver_phone}"}},"stream":"goat2"}}"#
        ),
        // extra unknown field (attempting escalation via accountVerified)
        format!(
            r#"{{"v":2,"mesh":"{mesh}","self":"{self_id}","tempWeb":{{"sessionId":"tws_0123456789abcdef","noisePub":"{noise_pub}","origin":"https://app.trygoat.ai","expiresAtMs":1770007200000,"idleTimeoutMs":1800000,"approverPhoneId":"{approver_phone}","accountVerified":true}},"stream":"goat2"}}"#
        ),
    ] {
        assert!(
            verify_service_identity(&sign_line(&bad_j), &pin).is_err(),
            "expected error for malformed v2/tempWeb line: {bad_j}"
        );
    }
}
