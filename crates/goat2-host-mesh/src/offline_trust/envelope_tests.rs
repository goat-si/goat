//! Envelope v3: round trip, AAD binding, signature checks and limits.

use ring::agreement::{ECDH_P256, EphemeralPrivateKey};
use ring::rand::SystemRandom;

use super::OfflineTrustError;
use super::envelope::{
    EnvelopeHeader, EnvelopeKind, EnvelopeSigner, MAX_ENVELOPE_TTL_MS, MAX_PAYLOAD_BYTES,
    SIG_PREFIX, open_uplink, seal_downlink, seal_uplink, verify_downlink,
};

const T0: u64 = 1_800_000_000_000;
const KEY: [u8; 32] = [0x42; 32];

fn phone() -> EnvelopeSigner {
    EnvelopeSigner::from_seed(&[7u8; 32]).unwrap()
}

fn host() -> EnvelopeSigner {
    EnvelopeSigner::from_seed(&[9u8; 32]).unwrap()
}

fn header(kind: EnvelopeKind, request_id: &str) -> EnvelopeHeader {
    EnvelopeHeader {
        kind,
        sequence: 1,
        issued_ms: T0,
        expires_ms: T0 + 60_000,
        key_epoch: 1,
        device_id: "phone-a".into(),
        host_node_id: "host-1".into(),
        request_id: request_id.into(),
    }
}

/// A valid P-256 public key (ring makes static keys only as ephemeral ones).
fn p256_pub() -> Vec<u8> {
    let eph = EphemeralPrivateKey::generate(&ECDH_P256, &SystemRandom::new()).unwrap();
    eph.compute_public_key().unwrap().as_ref().to_vec()
}

/// Re-signs an uplink envelope after editing it, so only the AEAD can catch the edit.
fn resign(signer: &EnvelopeSigner, envelope: &mut Vec<u8>) {
    envelope.truncate(envelope.len() - 64);
    let mut msg = SIG_PREFIX.to_vec();
    msg.extend_from_slice(envelope);
    let sig = signer.sign(&msg);
    envelope.extend_from_slice(&sig);
}

#[test]
fn uplink_round_trip_binds_the_header() {
    let h = header(EnvelopeKind::Approval, "req-1");
    let env = seal_uplink(&phone(), &KEY, &h, b"{\"decision\":\"accept\"}").unwrap();
    let opened = open_uplink(&phone().public_key(), &KEY, &env).unwrap();
    assert_eq!(opened.header, h);
    assert_eq!(opened.plaintext.as_slice(), b"{\"decision\":\"accept\"}");
}

#[test]
fn a_header_edit_fails_the_signature_and_with_a_new_signature_the_aead() {
    let env = seal_uplink(
        &phone(),
        &KEY,
        &header(EnvelopeKind::Approval, "req-1"),
        b"yes",
    )
    .unwrap();
    // request id "req-1" -> "req-2" (last header byte)
    let at = env.windows(5).position(|w| w == b"req-1").unwrap() + 4;
    let mut edited = env.clone();
    edited[at] = b'2';
    assert!(matches!(
        open_uplink(&phone().public_key(), &KEY, &edited),
        Err(OfflineTrustError::Untrusted)
    ));
    resign(&phone(), &mut edited);
    assert!(matches!(
        open_uplink(&phone().public_key(), &KEY, &edited),
        Err(OfflineTrustError::Tampered)
    ));

    // sequence, device id and host id are bound the same way
    for needle in [&b"phone-a"[..], &b"host-1"[..]] {
        let at = env.windows(needle.len()).position(|w| w == needle).unwrap();
        let mut edited = env.clone();
        edited[at] ^= 0x01;
        resign(&phone(), &mut edited);
        assert!(matches!(
            open_uplink(&phone().public_key(), &KEY, &edited),
            Err(OfflineTrustError::Tampered)
        ));
    }
    let mut edited = env.clone();
    edited[9] ^= 0x02; // low byte of the sequence (1 -> 3)
    resign(&phone(), &mut edited);
    assert!(matches!(
        open_uplink(&phone().public_key(), &KEY, &edited),
        Err(OfflineTrustError::Tampered)
    ));
}

#[test]
fn ciphertext_signature_and_signer_are_checked() {
    let env = seal_uplink(
        &phone(),
        &KEY,
        &header(EnvelopeKind::Approval, "req-1"),
        b"yes",
    )
    .unwrap();
    let mut flipped = env.clone();
    let mid = env.len() - 70;
    flipped[mid] ^= 0x80;
    assert!(matches!(
        open_uplink(&phone().public_key(), &KEY, &flipped),
        Err(OfflineTrustError::Untrusted)
    ));
    resign(&phone(), &mut flipped);
    assert!(matches!(
        open_uplink(&phone().public_key(), &KEY, &flipped),
        Err(OfflineTrustError::Tampered)
    ));

    let mut bad_sig = env.clone();
    let last = bad_sig.len() - 1;
    bad_sig[last] ^= 0x01;
    assert!(matches!(
        open_uplink(&phone().public_key(), &KEY, &bad_sig),
        Err(OfflineTrustError::Untrusted)
    ));

    // signed by someone else, or opened with another key
    let other = EnvelopeSigner::from_seed(&[8u8; 32]).unwrap();
    let forged = seal_uplink(
        &other,
        &KEY,
        &header(EnvelopeKind::Approval, "req-1"),
        b"yes",
    )
    .unwrap();
    assert!(matches!(
        open_uplink(&phone().public_key(), &KEY, &forged),
        Err(OfflineTrustError::Untrusted)
    ));
    assert!(matches!(
        open_uplink(&phone().public_key(), &[0x43; 32], &env),
        Err(OfflineTrustError::Tampered)
    ));
}

#[test]
fn limits_and_header_rules() {
    let h = header(EnvelopeKind::Approval, "req-1");
    assert!(seal_uplink(&phone(), &KEY, &h, &vec![0u8; MAX_PAYLOAD_BYTES]).is_ok());
    assert!(matches!(
        seal_uplink(&phone(), &KEY, &h, &vec![0u8; MAX_PAYLOAD_BYTES + 1]),
        Err(OfflineTrustError::PayloadTooLarge { .. })
    ));
    let mut long = h.clone();
    long.expires_ms = long.issued_ms + MAX_ENVELOPE_TTL_MS + 1;
    assert!(matches!(
        seal_uplink(&phone(), &KEY, &long, b"x"),
        Err(OfflineTrustError::Malformed(_))
    ));
    let mut zero = h.clone();
    zero.sequence = 0;
    assert!(matches!(
        seal_uplink(&phone(), &KEY, &zero, b"x"),
        Err(OfflineTrustError::Malformed(_))
    ));
    let mut big_id = h.clone();
    big_id.request_id = "r".repeat(129);
    assert!(matches!(
        seal_uplink(&phone(), &KEY, &big_id, b"x"),
        Err(OfflineTrustError::Malformed(_))
    ));

    let mut env = seal_uplink(&phone(), &KEY, &h, b"x").unwrap();
    env[0] = 2; // an older envelope version is never read as this one
    assert!(matches!(
        open_uplink(&phone().public_key(), &KEY, &env),
        Err(OfflineTrustError::Malformed(_))
    ));
    // a downlink kind is refused on the uplink and the reverse
    assert!(seal_uplink(&phone(), &KEY, &header(EnvelopeKind::Message, "m"), b"x").is_err());
    assert!(seal_downlink(&host(), &p256_pub(), &h, b"x").is_err());
}

#[test]
fn downlink_is_signed_for_one_recipient() {
    let recipient = p256_pub();
    let h = header(EnvelopeKind::Message, "msg-1");
    let env = seal_downlink(&host(), &recipient, &h, b"hello phone").unwrap();
    assert_eq!(
        verify_downlink(&host().public_key(), &recipient, &env).unwrap(),
        h
    );
    // another recipient, another host key, or a flipped byte fail
    assert!(matches!(
        verify_downlink(&host().public_key(), &p256_pub(), &env),
        Err(OfflineTrustError::Untrusted)
    ));
    assert!(matches!(
        verify_downlink(&phone().public_key(), &recipient, &env),
        Err(OfflineTrustError::Untrusted)
    ));
    let mut flipped = env.clone();
    let mid = env.len() / 2;
    flipped[mid] ^= 0x01;
    assert!(verify_downlink(&host().public_key(), &recipient, &flipped).is_err());
    // not a point on the curve
    assert!(seal_downlink(&host(), &[4u8; 65], &h, b"x").is_err());
}
