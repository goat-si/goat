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
        // pairing.ts HOST refuses these labels, so the host never writes them (review of f4668a609, P2)
        "wss://-x",
        "wss://x-.example",
        "wss://a..example",
        "wss://.example",
    ] {
        assert_eq!(
            pair_qr("cc5gqlek2e2rhfy6rnliqgvlrm", &noise, &secret, 1, &[bad]),
            Err(PairQrError::Relay),
            "{bad}"
        );
    }
}

// Shared with packages/v1/pen-protocol/src/client/pairing.test.ts (SHARED, V1_VECTOR, V2_VECTOR, V2_NO_RELAY_VECTOR): the
// phone's decoder reads exactly these bytes.
const V1_VECTOR: &str = "0110ba682c8ad13513971e8b56881aab8b07070707070707070707070707070707070707070707070707070707070707075a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a0102030401137773733a2f2f72656c61792e6578616d706c65";
const V2_VECTOR: &str = "0210ba682c8ad13513971e8b56881aab8b07070707070707070707070707070707070707070707070707070707070707075a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a0102030401137773733a2f2f72656c61792e6578616d706c65030464650102b7ad06fd7a115ca1e000000000000000000009b7ad04c0a80114b7ad";
const V2_NO_RELAY_VECTOR: &str = "0210ba682c8ad13513971e8b56881aab8b07070707070707070707070707070707070707070707070707070707070707075a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a0102030400010464650102b7ad";
const SHARED_NODE: &str = "cc5gqlek2e2rhfy6rnliqgvlrm";

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn addr(s: &str) -> std::net::SocketAddr {
    s.parse().unwrap()
}

/// CONTRACT v1.7 "Pairing QR": with direct addresses the host writes version 2 byte for byte as the phone reads it;
/// without one it writes version 1, byte for byte what pair_qr writes and every older phone reads.
#[test]
fn the_v2_pair_qr_matches_the_shared_vectors_and_stays_v1_without_an_address() {
    let secret = InviteSecret::from_bytes([0x5a; 32]);
    let noise = [7u8; 32];
    let direct = [
        addr("100.101.1.2:47021"),
        addr("[fd7a:115c:a1e0::9]:47021"),
        addr("192.168.1.20:47021"),
    ];
    let relay = ["wss://relay.example"];
    let v2 = pair_qr_direct(SHARED_NODE, &noise, &secret, 0x0102_0304, &relay, &direct).unwrap();
    assert_eq!(v2, unhex(V2_VECTOR));
    assert_eq!(v2[0], PAIR_QR_VERSION_DIRECT);
    let alone =
        pair_qr_direct(SHARED_NODE, &noise, &secret, 0x0102_0304, &[], &direct[..1]).unwrap();
    assert_eq!(alone, unhex(V2_NO_RELAY_VECTOR));
    let v1 = pair_qr_direct(SHARED_NODE, &noise, &secret, 0x0102_0304, &relay, &[]).unwrap();
    assert_eq!(v1, unhex(V1_VECTOR));
    assert_eq!(
        v1,
        pair_qr(SHARED_NODE, &noise, &secret, 0x0102_0304, &relay).unwrap()
    );
    assert_eq!(
        pair_qr_direct(SHARED_NODE, &noise, &secret, 1, &[], &[]),
        Err(PairQrError::RelayCount)
    );
}

/// The host never writes a QR the phone refuses: only RFC 1918, 100.64.0.0/10 and fc00::/7 addresses with a port, at
/// most four, each once, and at most two relays.
#[test]
fn a_v2_pair_qr_refuses_what_the_phone_refuses() {
    let secret = InviteSecret::from_bytes([0x5a; 32]);
    let noise = [7u8; 32];
    let qr = |relays: &[&str], direct: &[&str]| {
        let direct: Vec<_> = direct.iter().map(|s| addr(s)).collect();
        pair_qr_direct(SHARED_NODE, &noise, &secret, 1, relays, &direct)
    };
    for public in [
        "8.8.8.8:47021",
        "127.0.0.1:47021",
        "100.128.0.1:47021",
        "169.254.1.1:47021",
        "[fe80::1]:47021",
        "[::ffff:10.0.0.1]:47021",
        "[2001:db8::1]:47021",
        "[fd7a:115c:a1e0::9%3]:47021",
    ] {
        assert_eq!(qr(&[], &[public]), Err(PairQrError::Direct), "{public}");
    }
    assert_eq!(qr(&[], &["10.0.0.1:0"]), Err(PairQrError::DirectPort));
    assert_eq!(
        qr(&[], &["10.0.0.1:1", "10.0.0.1:1"]),
        Err(PairQrError::DirectDuplicate)
    );
    assert_eq!(
        qr(
            &[],
            &[
                "10.0.0.1:1",
                "10.0.0.2:1",
                "10.0.0.3:1",
                "10.0.0.4:1",
                "10.0.0.5:1"
            ]
        ),
        Err(PairQrError::DirectCount)
    );
    assert_eq!(
        qr(
            &["wss://a.example", "wss://b.example", "wss://c.example"],
            &["10.0.0.1:1"]
        ),
        Err(PairQrError::RelayCount)
    );
    assert!(
        qr(
            &["wss://a.example", "wss://b.example"],
            &["172.31.255.255:65535"]
        )
        .is_ok()
    );
}

/// What the host puts in a QR from the node's candidates (the service.invite answer): Tailscale first, IPv4 then IPv6,
/// then the LAN; only what a phone may dial, canonical, at most four.
#[test]
fn qr_direct_addrs_puts_tailscale_first_and_keeps_only_dialable_addresses() {
    let candidates: Vec<String> = [
        "10.1.2.3:47021",
        "100.101.1.2:47021",
        "127.0.0.1:47021",
        "172.16.0.9:47021",
        "192.168.1.20:47021",
        "8.8.8.8:47021",
        "[fd00::5]:47021",
        "[fd7a:115c:a1e0::9]:47021",
        "[fe80::1]:47021",
        "10.01.2.3:47021",
        "host.example:47021",
        "10.1.2.3:47021",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    assert_eq!(
        qr_direct_addrs(&candidates),
        vec![
            addr("100.101.1.2:47021"),
            addr("[fd7a:115c:a1e0::9]:47021"),
            addr("10.1.2.3:47021"),
            addr("172.16.0.9:47021"),
        ]
    );
    assert_eq!(qr_direct_addrs(&[]), Vec::<std::net::SocketAddr>::new());
}
