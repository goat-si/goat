//! Canonical length-prefixed binary transcripts and Ed25519 verification for C4 Mobile QR
//! Permanent Mesh Join and Ephemeral Temporary Web Login.
//!
//! Byte-for-byte compatible with Go (`pen/internal/login/qr_transcript.go`) and TypeScript
//! (`packages/shared/src/qrApproval.ts`).

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::signature::{ED25519, UnparsedPublicKey};
use sha2::{Digest as _, Sha256};

/// Maximum allowed temporary web session lifetime (4 hours).
pub const TEMP_WEB_MAX_TTL_MS: u64 = 4 * 60 * 60 * 1000;
/// Minimum allowed temporary web session lifetime (1 hour).
pub const TEMP_WEB_MIN_TTL_MS: u64 = 60 * 60 * 1000;
/// Default temporary web session lifetime (2 hours).
pub const TEMP_WEB_DEFAULT_TTL_MS: u64 = 2 * 60 * 60 * 1000;
/// Maximum allowed idle timeout for temporary web sessions (30 minutes).
pub const TEMP_WEB_MAX_IDLE_MS: u64 = 30 * 60 * 1000;
/// Minimum allowed idle timeout for temporary web sessions (5 minutes).
pub const TEMP_WEB_MIN_IDLE_MS: u64 = 5 * 60 * 1000;

fn append_lp(out: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    let len = u32::try_from(bytes.len()).expect("transcript field exceeds u32::MAX");
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(bytes);
}

/// Decodes a canonical unpadded base64url 32-byte key.
pub fn decode_b64url_32(s: &str) -> Option<[u8; 32]> {
    if s.len() != 43 {
        return None;
    }
    let raw = URL_SAFE_NO_PAD.decode(s).ok()?;
    if raw.len() != 32 || URL_SAFE_NO_PAD.encode(&raw) != s {
        return None;
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&raw);
    Some(out)
}

/// Decodes a canonical unpadded base64url 64-byte Ed25519 signature.
pub fn decode_b64url_64(s: &str) -> Option<[u8; 64]> {
    if s.len() != 86 {
        return None;
    }
    let raw = URL_SAFE_NO_PAD.decode(s).ok()?;
    if raw.len() != 64 || URL_SAFE_NO_PAD.encode(&raw) != s {
        return None;
    }
    let mut out = [0u8; 64];
    out.copy_from_slice(&raw);
    Some(out)
}

/// `base64url(SHA-256(signPub(32) || 0x00 || noisePub(32)))` — 43 chars.
pub fn device_pub_key_hash_b64url(sign_pub: &[u8; 32], noise_pub: &[u8; 32]) -> String {
    let mut h = Sha256::new();
    h.update(sign_pub);
    h.update([0x00]);
    h.update(noise_pub);
    URL_SAFE_NO_PAD.encode(h.finalize())
}

/// `"goat2-phone-bind-pair/v1\0" || noisePub(32) || handshakeHash(32) || signPub(32)`.
pub fn phone_bind_pair_v1(
    noise_pub: &[u8; 32],
    handshake_hash: &[u8; 32],
    sign_pub: &[u8; 32],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(25 + 96);
    out.extend_from_slice(b"goat2-phone-bind-pair/v1\0");
    out.extend_from_slice(noise_pub);
    out.extend_from_slice(handshake_hash);
    out.extend_from_slice(sign_pub);
    out
}

/// `"goat2-phone-bind-session/v1\0" || lp(meshId) || lp(phoneId) || uint64BE(pairingGen) || noisePub(32) || signPub(32)`.
pub fn phone_bind_session_v1(
    mesh_id: &str,
    phone_id: &str,
    pairing_gen: u64,
    noise_pub: &[u8; 32],
    sign_pub: &[u8; 32],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(28 + 16 + mesh_id.len() + phone_id.len() + 72);
    out.extend_from_slice(b"goat2-phone-bind-session/v1\0");
    append_lp(&mut out, mesh_id);
    append_lp(&mut out, phone_id);
    out.extend_from_slice(&pairing_gen.to_be_bytes());
    out.extend_from_slice(noise_pub);
    out.extend_from_slice(sign_pub);
    out
}

/// Parameters for `MeshJoinApproveV1`.
pub struct MeshJoinApproveV1Params<'a> {
    pub mesh_id: &'a str,
    pub account_id: &'a str,
    pub approver_node_id: &'a str,
    pub request_id: &'a str,
    pub join_challenge: &'a str,
    pub qr_expires_at_ms: u64,
    pub new_device_sign_pub: &'a [u8; 32],
    pub new_device_noise_pub: &'a [u8; 32],
    pub host_fingerprint: &'a str,
    pub verify_code: &'a str,
    pub approver_phone_id: &'a str,
    pub approver_sign_pub: &'a [u8; 32],
    pub approved_at_ms: u64,
}

/// Canonical `MeshJoinApproveV1` transcript.
pub fn mesh_join_approve_v1(p: &MeshJoinApproveV1Params<'_>) -> Vec<u8> {
    let mut out = Vec::with_capacity(256);
    out.extend_from_slice(b"goat2-qr-mesh-join/v1\0");
    append_lp(&mut out, p.mesh_id);
    append_lp(&mut out, p.account_id);
    append_lp(&mut out, p.approver_node_id);
    append_lp(&mut out, p.request_id);
    append_lp(&mut out, p.join_challenge);
    out.extend_from_slice(&p.qr_expires_at_ms.to_be_bytes());
    out.extend_from_slice(p.new_device_sign_pub);
    out.extend_from_slice(p.new_device_noise_pub);
    append_lp(&mut out, p.host_fingerprint);
    append_lp(&mut out, p.verify_code);
    append_lp(&mut out, p.approver_phone_id);
    out.extend_from_slice(p.approver_sign_pub);
    out.extend_from_slice(&p.approved_at_ms.to_be_bytes());
    out
}

/// Parameters for `TempWebGrantV1Transcript`.
pub struct TempWebGrantV1Params<'a> {
    pub account_id: &'a str,
    pub mesh_id: &'a str,
    pub target_node_id: &'a str,
    pub grant_id: &'a str,
    pub session_id: &'a str,
    pub nonce: &'a str,
    pub origin: &'a str,
    pub web_sign_pub: &'a [u8; 32],
    pub web_noise_pub: &'a [u8; 32],
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
    pub idle_timeout_ms: u64,
    pub approver_phone_id: &'a str,
    pub approver_sign_pub: &'a [u8; 32],
}

/// Canonical `TempWebGrantV1Transcript`.
pub fn temp_web_grant_v1_transcript(p: &TempWebGrantV1Params<'_>) -> Vec<u8> {
    let mut out = Vec::with_capacity(320);
    out.extend_from_slice(b"goat2-temp-web-grant/v1\0");
    append_lp(&mut out, p.account_id);
    append_lp(&mut out, p.mesh_id);
    append_lp(&mut out, p.target_node_id);
    append_lp(&mut out, p.grant_id);
    append_lp(&mut out, p.session_id);
    append_lp(&mut out, p.nonce);
    append_lp(&mut out, p.origin);
    out.extend_from_slice(p.web_sign_pub);
    out.extend_from_slice(p.web_noise_pub);
    append_lp(&mut out, "temporary_web_session");
    out.extend_from_slice(&p.issued_at_ms.to_be_bytes());
    out.extend_from_slice(&p.expires_at_ms.to_be_bytes());
    out.extend_from_slice(&p.idle_timeout_ms.to_be_bytes());
    append_lp(&mut out, p.approver_phone_id);
    out.extend_from_slice(p.approver_sign_pub);
    out
}

/// Verifies an Ed25519 signature over `msg` using `pub_key`.
pub fn verify_ed25519(pub_key: &[u8; 32], msg: &[u8], sig: &[u8; 64]) -> bool {
    UnparsedPublicKey::new(&ED25519, pub_key)
        .verify(msg, sig)
        .is_ok()
}

#[cfg(test)]
mod tests {
    use ring::signature::{Ed25519KeyPair, KeyPair as _};

    use super::*;

    fn seq32(start: u8) -> [u8; 32] {
        let mut b = [0u8; 32];
        for (i, slot) in b.iter_mut().enumerate() {
            *slot = start.wrapping_add(i as u8);
        }
        b
    }

    #[test]
    fn golden_transcript_and_ed25519_verification_roundtrip() {
        let seed = seq32(0x01);
        let kp = Ed25519KeyPair::from_seed_unchecked(&seed).expect("ed25519 seed");
        let mut sign_pub = [0u8; 32];
        sign_pub.copy_from_slice(kp.public_key().as_ref());
        let noise_pub = seq32(0x21);
        let handshake = seq32(0x41);

        let pair_msg = phone_bind_pair_v1(&noise_pub, &handshake, &sign_pub);
        assert!(pair_msg.starts_with(b"goat2-phone-bind-pair/v1\0"));
        assert_eq!(pair_msg.len(), 25 + 96);

        let sig_bytes: [u8; 64] = kp.sign(&pair_msg).as_ref().try_into().unwrap();
        assert!(verify_ed25519(&sign_pub, &pair_msg, &sig_bytes));
        let mut tampered = pair_msg.clone();
        tampered[30] ^= 0x01;
        assert!(!verify_ed25519(&sign_pub, &tampered, &sig_bytes));

        let sess_msg = phone_bind_session_v1(
            "mesh_01",
            "aaaaaaaaaaaaaaaaaaaaaaaaaa",
            42,
            &noise_pub,
            &sign_pub,
        );
        assert!(sess_msg.starts_with(b"goat2-phone-bind-session/v1\0"));

        let mesh_msg = mesh_join_approve_v1(&MeshJoinApproveV1Params {
            mesh_id: "mesh_01",
            account_id: "acct_01",
            approver_node_id: "bbbbbbbbbbbbbbbbbbbbbbbbbb",
            request_id: "req_0123456789abcdef",
            join_challenge: "chal_0123456789abcdef",
            qr_expires_at_ms: 1_770_000_090_000,
            new_device_sign_pub: &seq32(0x61),
            new_device_noise_pub: &seq32(0x81),
            host_fingerprint: "8D65 E213 933E 02A1",
            verify_code: "482 910",
            approver_phone_id: "aaaaaaaaaaaaaaaaaaaaaaaaaa",
            approver_sign_pub: &sign_pub,
            approved_at_ms: 1_770_000_010_000,
        });
        let mesh_sig: [u8; 64] = kp.sign(&mesh_msg).as_ref().try_into().unwrap();
        assert!(verify_ed25519(&sign_pub, &mesh_msg, &mesh_sig));

        let web_msg = temp_web_grant_v1_transcript(&TempWebGrantV1Params {
            account_id: "acct_01",
            mesh_id: "mesh_01",
            target_node_id: "bbbbbbbbbbbbbbbbbbbbbbbbbb",
            grant_id: "grant_0123456789abcdef",
            session_id: "sess_0123456789abcdef",
            nonce: "nonce_0123456789abcdef",
            origin: "https://app.trygoat.ai",
            web_sign_pub: &seq32(0xa1),
            web_noise_pub: &seq32(0xc1),
            issued_at_ms: 1_770_000_000_000,
            expires_at_ms: 1_770_007_200_000,
            idle_timeout_ms: 1_800_000,
            approver_phone_id: "aaaaaaaaaaaaaaaaaaaaaaaaaa",
            approver_sign_pub: &sign_pub,
        });
        let web_sig: [u8; 64] = kp.sign(&web_msg).as_ref().try_into().unwrap();
        assert!(verify_ed25519(&sign_pub, &web_msg, &web_sig));

        let hash = device_pub_key_hash_b64url(&sign_pub, &noise_pub);
        assert_eq!(hash.len(), 43);
    }

    #[test]
    fn cross_language_golden_sha256_vectors_match_ts_and_go() {
        fn sha256_hex(bytes: &[u8]) -> String {
            let digest = Sha256::digest(bytes);
            let mut out = String::with_capacity(64);
            for b in digest {
                use std::fmt::Write as _;
                let _ = write!(&mut out, "{b:02x}");
            }
            out
        }

        // Device pubkey hash golden vector
        assert_eq!(
            device_pub_key_hash_b64url(&seq32(0x10), &seq32(0x40)),
            "dtREBKVoRJMK2oTcdzpaEaj5dr7ZDGCulF_NNP1PzsI"
        );

        // PhoneBindPairV1 golden vector
        let pair_bytes = phone_bind_pair_v1(&seq32(0x01), &seq32(0x21), &seq32(0x41));
        assert_eq!(
            sha256_hex(&pair_bytes),
            "01c13c8cb542fab4b7ee4b5a13c1f326df29d02077bb508c62c082c4ca7f44e3"
        );

        // PhoneBindSessionV1 golden vector
        let sess_bytes = phone_bind_session_v1(
            "mesh-golden-1",
            "phone-golden-1",
            7,
            &seq32(0x01),
            &seq32(0x41),
        );
        assert_eq!(
            sha256_hex(&sess_bytes),
            "a7c5e0a30d675c6aed92eb193c8922192393ee866a3204bf6ab0719e3350744c"
        );

        // MeshJoinApproveV1 golden vector
        let mesh_bytes = mesh_join_approve_v1(&MeshJoinApproveV1Params {
            mesh_id: "mesh-golden-1",
            account_id: "acct-golden-1",
            approver_node_id: "node-approver-1",
            request_id: "req_0123456789abcdef01",
            join_challenge: "abcdefghijklmnopqrstuv",
            qr_expires_at_ms: 1_765_497_690_000,
            new_device_sign_pub: &seq32(0x11),
            new_device_noise_pub: &seq32(0x31),
            host_fingerprint: "fp-sha256-deadbeef",
            verify_code: "482913",
            approver_phone_id: "phone-golden-1",
            approver_sign_pub: &seq32(0x51),
            approved_at_ms: 1_765_497_642_123,
        });
        assert_eq!(
            sha256_hex(&mesh_bytes),
            "28bab026022fde730ce008f1131dc13ab9450bd0ec2aaf77ed48b5b3978bbf02"
        );

        // TempWebGrantV1 golden vector
        let web_bytes = temp_web_grant_v1_transcript(&TempWebGrantV1Params {
            account_id: "acct-golden-1",
            mesh_id: "mesh-golden-1",
            target_node_id: "node-target-1",
            grant_id: "grant-golden-1",
            session_id: "sess_0123456789abcdef0",
            nonce: "0123456789abcdefghijkl",
            origin: "https://app.trygoat.ai",
            web_sign_pub: &seq32(0x71),
            web_noise_pub: &seq32(0x91),
            issued_at_ms: 1_765_497_600_000,
            expires_at_ms: 1_765_504_800_000,
            idle_timeout_ms: 1_800_000,
            approver_phone_id: "phone-golden-1",
            approver_sign_pub: &seq32(0xb1),
        });
        assert_eq!(
            sha256_hex(&web_bytes),
            "d8dfa2a87b5b76725ade89cb2cb23e9dea5c538f57c97313b8361d8626e66c69"
        );
    }
}
