//! The P1-0 facade (D3): `pen::identity` and the root alias `identity` are the phone transport's module, and a node
//! identity derived through either path matches Go's vector `pen/protocol/vectors/identity.json`.

use serde_json::Value;

const VECTOR: &str = include_str!("../../../pen/protocol/vectors/identity.json");

fn unhex_32(s: &str) -> [u8; 32] {
    assert_eq!(s.len(), 64, "hex key of 32 bytes: {s}");
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).expect("hex digit");
    }
    out
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn field<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key]
        .as_str()
        .unwrap_or_else(|| panic!("identity.json has no string {key}"))
}

#[test]
fn node_identity_through_both_facade_paths_matches_the_go_vector() {
    let v: Value = serde_json::from_str(VECTOR).expect("identity.json parses");
    assert_eq!(field(&v, "encoding"), "hex");
    let seeds = (
        unhex_32(field(&v, "signSeed")),
        unhex_32(field(&v, "noisePriv")),
    );

    let via_pen = goat2_pen_proto::pen::identity::PenIdentity::from_seeds(seeds.0, seeds.1)
        .expect("pen:: path");
    let via_root =
        goat2_pen_proto::identity::PenIdentity::from_seeds(seeds.0, seeds.1).expect("root alias");
    for id in [&via_pen, &via_root] {
        assert_eq!(hex(id.sign_pub()), field(&v, "signPub"));
        assert_eq!(hex(id.noise_pub()), field(&v, "noisePub"));
        assert_eq!(id.node_id(), field(&v, "nodeId"));
        assert_eq!(id.fingerprint(), field(&v, "fingerprint"));
    }
}
