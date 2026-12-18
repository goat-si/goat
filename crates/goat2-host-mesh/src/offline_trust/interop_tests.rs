//! Interop with the phone side (`pen/internal/phoneoracle/offline.go`): an approval sealed by the Go outbox
//! opens here; the downlink fixtures the Go tests open were sealed by this crate.

use super::OfflineTrustError;
use super::envelope::{EnvelopeKind, EnvelopeSigner, open_uplink, verify_downlink};

const T0: u64 = 1_800_000_000_000;

/// Sealed by `sealOfflineUplink` (Go): phone Ed25519 seed [7; 32], uplink key [0x42; 32], epoch 1,
/// sequence 1, device "phone-a", host "host-1", request "req-interop", payload "approve:interop".
const GO_UPLINK: &[&str] = &[
    "03030000000000000001000001a3185c5000000001a318933e8000000001000770686f6e652d610006686f73742d3100",
    "0b7265712d696e7465726f70ea4a6c63e29c520abef5507b132ec5f9954776aebebe7b92421eea691446d22c62221caa",
    "5c575be9a0956584a33402e6d50c5ce27b6b240c0c9209f8cdff6dbf9dceea8f78c774c4fdf228e0e20d74b2298684df",
    "90d603cb6cc4dc61ae1330c90f3d3a622a69b35e501b582476c87421e4b70f7545a108c420501c6e8cba39d1c8631cb9",
    "adbd8c0e78df5d44526d3b6072838d208ce8f10c2a4cded85d867519c3f7df5a15dfa157495f02",
];

/// The phone's P-256 public key the downlink fixtures in `offline_outbox_test.go` are sealed to.
const PHONE_P256_PUB: &str = "042632311372218ff44d0d802a365acf84f1022c4681235eac9d04e0fc130f843940fb6f827a8f87486e6f5a7e9bebf77acc2b13aff1ee062f3817eb9e2bd55193";

/// The message fixture `offline_outbox_test.go` opens, sealed here with host seed [9; 32].
const RUST_DOWNLINK_MESSAGE: &[&str] = &[
    "03010000000000000001000001a3185c5000000001a318933e8000000000000770686f6e652d610006686f73742d3100",
    "0b6d73672d696e7465726f70fd1724385aa0c75b64fb78cd602fa1d991fdebf76b13c58ed702eac835e9f61804fe17dc",
    "7247512e6561e5052d49267d33747160bc70856a3ad8060ff12ad313532659ab27e79997a64366349aff1a75990c24c2",
    "d23d13e660625ac21cb38704643b156a8e3050fd7f481879a42a1f663d89d9a33cf596327eaafc52a34c70047b024edb",
    "2662856ae4a85cfe06c56d48ba4461e88e4bfb0bce6ee0cab7e1aaf5405578b3acb4f845b0c0e3c722cdc7e681ad22a2",
    "7e189f04b3b465d674b2a1891a9a4c05c0886904bfdee404",
];

fn unhex(parts: &[&str]) -> Vec<u8> {
    let s: String = parts.concat();
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

#[test]
fn an_approval_sealed_by_the_phone_opens_here() {
    let phone = EnvelopeSigner::from_seed(&[7u8; 32]).unwrap();
    let env = unhex(GO_UPLINK);
    let opened = open_uplink(&phone.public_key(), &[0x42; 32], &env).unwrap();
    assert_eq!(opened.header.kind, EnvelopeKind::Approval);
    assert_eq!(opened.header.sequence, 1);
    assert_eq!(opened.header.key_epoch, 1);
    assert_eq!(
        (opened.header.issued_ms, opened.header.expires_ms),
        (T0, T0 + 3_600_000)
    );
    assert_eq!(opened.header.device_id, "phone-a");
    assert_eq!(opened.header.host_node_id, "host-1");
    assert_eq!(opened.header.request_id, "req-interop");
    assert_eq!(opened.plaintext.as_slice(), b"approve:interop");

    let mut flipped = env.clone();
    let in_ciphertext = env.len() - 70;
    flipped[in_ciphertext] ^= 0x01;
    assert!(matches!(
        open_uplink(&phone.public_key(), &[0x42; 32], &flipped),
        Err(OfflineTrustError::Untrusted)
    ));
}

#[test]
fn the_downlink_fixture_the_phone_opens_is_signed_by_this_host() {
    let host = EnvelopeSigner::from_seed(&[9u8; 32]).unwrap();
    let header = verify_downlink(
        &host.public_key(),
        &unhex(&[PHONE_P256_PUB]),
        &unhex(RUST_DOWNLINK_MESSAGE),
    )
    .unwrap();
    assert_eq!(header.kind, EnvelopeKind::Message);
    assert_eq!(header.request_id, "msg-interop");
}
