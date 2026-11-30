//! Against Go-generated pen/protocol/vectors/servicepair.json (session.go ServiceInviteID, ServicePSK, PairCode).

use super::*;

const VECTORS: &str = include_str!("../../../../pen/protocol/vectors/servicepair.json");

fn hex32(s: &str) -> [u8; 32] {
    let b: Vec<u8> = (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect();
    b.try_into().unwrap()
}

#[test]
fn invite_id_psk_and_code_match_the_go_vectors() {
    let v: serde_json::Value = serde_json::from_str(VECTORS).unwrap();
    let secret = InviteSecret::from_bytes(hex32(v["secret"].as_str().unwrap()));
    let node = &v["node"];
    let node_id = node["nodeId"].as_str().unwrap();
    let noise = decode_key32(node["noisePub"].as_str().unwrap()).unwrap();
    let name = v["name"].as_str().unwrap();
    assert_eq!(
        invite_id(PenChannel::Release, &secret),
        v["inviteId"].as_str().unwrap()
    );
    assert_eq!(
        invite_psk(PenChannel::Release, &secret, node_id, &noise, name),
        hex32(v["psk"].as_str().unwrap())
    );
    assert_eq!(
        pair_code_from_sas(v["sasText"].as_str().unwrap()).unwrap(),
        v["code"].as_str().unwrap()
    );
    for c in v["codes"].as_array().unwrap() {
        let mut sas = [0u8; 32];
        sas[..8]
            .copy_from_slice(&hex32(&format!("{:0<64}", c["sasPrefix"].as_str().unwrap()))[..8]);
        assert_eq!(pair_code(&sas), c["code"].as_str().unwrap());
    }
    // a Dev secret derives other values: a Dev QR never pairs with a release node
    assert_ne!(
        invite_id(PenChannel::Dev, &secret),
        v["inviteId"].as_str().unwrap()
    );
    assert_ne!(
        invite_psk(PenChannel::Dev, &secret, node_id, &noise, name),
        hex32(v["psk"].as_str().unwrap())
    );
}

/// The payload has v1's layout byte for byte (pairing.ts decodePairQr reads it back), and the secret never shows in
/// a Debug.
#[test]
fn the_pair_qr_has_v1_layout_and_the_secret_never_shows() {
    let secret = InviteSecret::from_bytes([0x5a; 32]);
    let noise = [7u8; 32];
    let qr = pair_qr(
        "cc5gqlek2e2rhfy6rnliqgvlrm",
        &noise,
        &secret,
        0x0102_0304,
        &["wss://relay.example", "https://r2.example:443"],
    )
    .unwrap();
    assert_eq!(qr[0], 1);
    // the second relay is kept in v1's normal form, without :443
    assert_eq!(qr.len(), 86 + 1 + 19 + 1 + 18);
    assert_eq!(&qr[106..], b"\x12https://r2.example");
    assert_eq!(&qr[17..49], &noise);
    assert_eq!(&qr[49..81], &[0x5a; 32]);
    assert_eq!(&qr[81..85], &[1, 2, 3, 4]);
    assert_eq!(qr[85], 2);
    assert_eq!(&qr[86..87], &[19]);
    assert_eq!(&qr[87..106], b"wss://relay.example");
    // node id bytes: the 26 base32 characters decoded
    let id = base32_decode("cc5gqlek2e2rhfy6rnliqgvlrm").unwrap();
    assert_eq!(&qr[1..17], &id);
    assert!((88..=216).contains(&qr.len()));
    let link = pair_link("goat2", &qr);
    assert!(link.starts_with("goat2://pair?pen="));
    assert!(!format!("{secret:?}").contains("5a"));
    // refusals
    assert_eq!(
        pair_qr("short", &noise, &secret, 1, &["wss://r.example"]),
        Err(PairQrError::NodeId)
    );
    assert_eq!(
        pair_qr("cc5gqlek2e2rhfy6rnliqgvlrm", &noise, &secret, 1, &[]),
        Err(PairQrError::RelayCount)
    );
    // v1 normalises relays (scheme and host case, :443): two spellings of one relay are a duplicate, and an all-zero
    // node key is refused (decodePairQr relay-duplicate, server-key)
    let qr = pair_qr(
        "cc5gqlek2e2rhfy6rnliqgvlrm",
        &noise,
        &secret,
        1,
        &["WSS://Relay.Example:443"],
    )
    .unwrap();
    assert_eq!(&qr[86..], b"\x13wss://relay.example");
    assert_eq!(
        pair_qr(
            "cc5gqlek2e2rhfy6rnliqgvlrm",
            &noise,
            &secret,
            1,
            &["wss://r.example", "WSS://R.example:443"]
        ),
        Err(PairQrError::RelayDuplicate)
    );
    assert_eq!(
        pair_qr(
            "cc5gqlek2e2rhfy6rnliqgvlrm",
            &[0; 32],
            &secret,
            1,
            &["wss://r.example"]
        ),
        Err(PairQrError::NodeKey)
    );
    for bad in [
        "http://r.example",
        "wss://r.example/path",
        "wss://r.example:8443",
        "wss://User@r.example",
    ] {
        assert_eq!(
            pair_qr("cc5gqlek2e2rhfy6rnliqgvlrm", &noise, &secret, 1, &[bad]),
            Err(PairQrError::Relay),
            "{bad}"
        );
    }
}
