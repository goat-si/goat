//! The raw initiator against Go's own handshakes (`pen/conformance-vectors/01-noise-handshake.json`): with Go's keys and
//! payload line it writes Go's message 1, reads Go's message 2 and makes Go's records.

use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_testkit::RawInitiator;
use goat2_pen_testkit::pairing::{pair_code, pair_sas};
use serde_json::Value;

fn unhex(v: &Value) -> Vec<u8> {
    let s = v.as_str().unwrap();
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn key(v: &Value) -> [u8; 32] {
    unhex(v).try_into().unwrap()
}

#[test]
fn it_writes_and_reads_what_go_did() {
    let v: Value = serde_json::from_str(include_str!(
        "../../../pen/conformance-vectors/01-noise-handshake.json"
    ))
    .unwrap();
    let id =
        |v: &Value| PenIdentity::from_seeds(key(&v["signSeed"]), key(&v["noisePriv"])).unwrap();
    let (node, phone) = (id(&v["responder"]), id(&v["initiator"]));
    for t in [
        &v["ikClassical"],
        &v["ikpsk2Join"],
        &v["ikpsk2ServicePair"]["transcript"],
    ] {
        let kind = u8::try_from(t["kind"].as_u64().unwrap()).unwrap();
        let psk = t.get("psk").map(key);
        let start = |line: &[u8]| {
            RawInitiator::start(
                ChannelTag::Release,
                kind,
                &node.node_id(),
                node.noise_pub(),
                &phone,
                psk,
                line,
                key(&t["initiatorEphemeralPriv"]),
            )
        };
        let line = t["payload1"].as_str().unwrap().as_bytes();
        let (raw, message1) = start(line);
        assert_eq!(message1, unhex(&t["message1"]));
        let message2 = unhex(&t["message2"]);
        let mut s = raw.read_message2(&message2).unwrap();
        assert_eq!(s.answer, t["payload2"].as_str().unwrap().as_bytes());
        assert_eq!(s.handshake_hash, key(&t["handshakeHash"]));
        assert_eq!(s.confirm, unhex(&t["keyConfirmation"]));
        let text = |name: &str| t[name].as_str().unwrap().as_bytes().to_vec();
        assert_eq!(
            s.send
                .encrypt_record(&text("initiatorRecordPlaintext"))
                .unwrap(),
            unhex(&t["initiatorRecord"])
        );
        assert_eq!(
            s.recv
                .decrypt_record(&unhex(&t["responderRecord"]))
                .unwrap(),
            text("responderRecordPlaintext")
        );
        // an answer to other bytes is not an answer to these
        let (raw, _) = start(b"{\"v\":1,\"v\":1}\n");
        assert!(raw.read_message2(&message2).is_none());
    }
}

#[test]
fn the_pairing_code_is_gos() {
    let v: Value = serde_json::from_str(include_str!(
        "../../../pen/conformance-vectors/01-noise-handshake.json"
    ))
    .unwrap();
    let pair = &v["ikpsk2ServicePair"];
    let sas = pair_sas(&key(&pair["transcript"]["handshakeHash"]));
    assert_eq!(sas, key(&pair["sas"]));
    assert_eq!(pair_code(&sas), pair["code"].as_str().unwrap());
    let edges = pair["boundaryCodes"].as_array().unwrap();
    assert!(edges.len() >= 3);
    for edge in edges {
        let mut sas = [0; 32];
        sas[..8].copy_from_slice(&unhex(&edge["sasPrefix"]));
        assert_eq!(pair_code(&sas), edge["code"].as_str().unwrap());
    }
}
