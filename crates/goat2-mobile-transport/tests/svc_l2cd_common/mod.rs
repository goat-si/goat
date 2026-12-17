//! Shared helpers for the sleep ingress v2 / offline outbox v3 tests: a seeded entropy source,
//! host-role sealing and opening written independently of the core (the host side lives in
//! goat2-host-mesh), and the Go/Rust fixture files.
#![allow(
    dead_code,
    reason = "each test binary uses a different subset of these helpers"
)]

use std::path::PathBuf;
use std::sync::Arc;

use aes_gcm::Aes256Gcm;
use aes_gcm::aead::{Aead, KeyInit, Payload};
use goat2_mobile_transport::pen::identity::PenIdentity;
use goat2_mobile_transport::svc::{Entropy, EntropyError};
use hmac::{Hmac, Mac};
use p256::elliptic_curve::sec1::ToSec1Point;
use p256::{PublicKey, SecretKey};
use serde_json::Value;
use sha2::{Digest, Sha256};

pub const T0: i64 = 1_800_000_000_000;
pub const HOUR: i64 = 3_600_000;
pub const PHONE_SCALAR: &str = "066c7132fdcd49a12430a0d32ab64f397a2c6d887ceb517890471d7a54f14a58";
pub const ESCAPED_ID: &str = "req-<a&b>\u{2028}";
pub const AAD_PREFIX: &[u8] = b"goat-offline-trust-v3-aad\0";
pub const SIG_PREFIX: &[u8] = b"goat-offline-trust-v3-sig\0";

/// A deterministic byte stream: SHA-256(label | counter) blocks.
pub struct SeededEntropy {
    label: Vec<u8>,
    counter: u64,
}

impl SeededEntropy {
    pub fn new(label: &str) -> Self {
        Self {
            label: label.as_bytes().to_vec(),
            counter: 0,
        }
    }
}

impl Entropy for SeededEntropy {
    fn fill(&mut self, buf: &mut [u8]) -> Result<(), EntropyError> {
        for chunk in buf.chunks_mut(32) {
            let mut h = Sha256::new();
            h.update(&self.label);
            h.update(self.counter.to_be_bytes());
            self.counter += 1;
            chunk.copy_from_slice(&h.finalize()[..chunk.len()]);
        }
        Ok(())
    }
}

pub fn unhex(s: &str) -> Vec<u8> {
    assert!(s.len().is_multiple_of(2), "odd hex length");
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex"))
        .collect()
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn identity(seed: u8) -> Arc<PenIdentity> {
    Arc::new(PenIdentity::from_seeds([seed; 32], [seed ^ 0xff; 32]).expect("identity"))
}

pub fn fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/svc_l2cd")
}

pub fn read_vectors(name: &str) -> Value {
    let raw =
        std::fs::read_to_string(fixture_dir().join(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
    serde_json::from_str(&raw).expect("vectors json")
}

pub fn s<'a>(v: &'a Value, path: &str) -> &'a str {
    v.pointer(path)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("missing string {path}"))
}

pub fn n(v: &Value, path: &str) -> i64 {
    v.pointer(path)
        .and_then(Value::as_i64)
        .unwrap_or_else(|| panic!("missing number {path}"))
}

fn hkdf32(ikm: &[u8], salt: &[u8], info: &[u8]) -> [u8; 32] {
    let mut ext = <Hmac<Sha256> as Mac>::new_from_slice(salt).expect("hmac");
    ext.update(ikm);
    let prk = ext.finalize().into_bytes();
    let mut exp = <Hmac<Sha256> as Mac>::new_from_slice(&prk).expect("hmac");
    exp.update(info);
    exp.update(&[1]);
    exp.finalize().into_bytes().into()
}

/// Encodes an offline v3 header.
pub struct Hdr<'a> {
    pub kind: u8,
    pub seq: u64,
    pub issued: i64,
    pub expires: i64,
    pub epoch: u32,
    pub device: &'a str,
    pub host: &'a str,
    pub request: &'a str,
}

impl Hdr<'_> {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = vec![3, self.kind];
        out.extend_from_slice(&self.seq.to_be_bytes());
        out.extend_from_slice(&(self.issued as u64).to_be_bytes());
        out.extend_from_slice(&(self.expires as u64).to_be_bytes());
        out.extend_from_slice(&self.epoch.to_be_bytes());
        for id in [self.device, self.host, self.request] {
            out.extend_from_slice(&(id.len() as u16).to_be_bytes());
            out.extend_from_slice(id.as_bytes());
        }
        out
    }
}

/// Seals a host-to-phone envelope as the host does.
pub fn seal_downlink(
    host: &PenIdentity,
    recipient_pub: &[u8],
    h: &Hdr<'_>,
    plaintext: &[u8],
    entropy: &mut dyn Entropy,
) -> Vec<u8> {
    let hdr = h.encode();
    let recipient = PublicKey::from_sec1_bytes(recipient_pub).expect("recipient");
    let mut scalar = [0u8; 32];
    entropy.fill(&mut scalar).expect("entropy");
    let eph = SecretKey::from_slice(&scalar).expect("ephemeral scalar");
    let eph_pub = eph
        .public_key()
        .as_affine()
        .to_sec1_point(false)
        .as_bytes()
        .to_vec();
    let shared = p256::ecdh::diffie_hellman(eph.to_nonzero_scalar(), recipient.as_affine());
    let salt = [eph_pub.as_slice(), recipient_pub].concat();
    let key = hkdf32(
        shared.raw_secret_bytes(),
        &salt,
        b"goat-offline-trust-v3/downlink",
    );
    let mut nonce = [0u8; 12];
    entropy.fill(&mut nonce).expect("entropy");
    let signer = host.sign_pub().to_vec();
    let aad = [AAD_PREFIX, &hdr, &signer, &eph_pub, recipient_pub].concat();
    let ct = Aes256Gcm::new((&key).into())
        .encrypt(
            (&nonce).into(),
            Payload {
                msg: plaintext,
                aad: &aad,
            },
        )
        .expect("seal");
    let body = [hdr.as_slice(), &signer, &eph_pub, &nonce, &ct].concat();
    let sig = host
        .sign_ed25519(&[SIG_PREFIX, recipient_pub, &body].concat())
        .expect("sign");
    [body.as_slice(), &sig].concat()
}

/// Re-signs an edited host envelope, so only the AEAD can catch the edit.
pub fn resign_downlink(host: &PenIdentity, recipient_pub: &[u8], env: &[u8]) -> Vec<u8> {
    let body = &env[..env.len() - 64];
    let sig = host
        .sign_ed25519(&[SIG_PREFIX, recipient_pub, body].concat())
        .expect("sign");
    [body, &sig].concat()
}

/// An opened approval: (request id, sequence, device, host, plaintext).
pub type OpenedUplink = (String, u64, String, String, Vec<u8>);

/// Verifies and decrypts a phone-to-host approval as the host does.
pub fn open_uplink(
    phone_pub: &[u8; 32],
    uplink_key: &[u8],
    env: &[u8],
) -> Result<OpenedUplink, &'static str> {
    let mut at = 30;
    let mut ids = Vec::new();
    for _ in 0..3 {
        let len = u16::from_be_bytes([env[at], env[at + 1]]) as usize;
        ids.push(String::from_utf8(env[at + 2..at + 2 + len].to_vec()).map_err(|_| "utf8")?);
        at += 2 + len;
    }
    if env[0] != 3 || env[1] != 3 {
        return Err("not an approval");
    }
    let seq = u64::from_be_bytes(env[2..10].try_into().map_err(|_| "seq")?);
    let signer = &env[at..at + 32];
    if signer != phone_pub {
        return Err("signer");
    }
    let (body, sig) = env.split_at(env.len() - 64);
    goat2_mobile_transport::pen::identity::verify_ed25519(
        phone_pub,
        &[SIG_PREFIX, body].concat(),
        sig,
    )
    .map_err(|_| "signature")?;
    let salt = &body[at + 32..at + 64];
    let nonce: [u8; 12] = body[at + 64..at + 76].try_into().map_err(|_| "nonce")?;
    let key = hkdf32(uplink_key, salt, b"goat-offline-trust-v3/uplink");
    let aad = [AAD_PREFIX, &body[..at], signer].concat();
    let pt = Aes256Gcm::new((&key).into())
        .decrypt(
            (&nonce).into(),
            Payload {
                msg: &body[at + 76..],
                aad: &aad,
            },
        )
        .map_err(|_| "tampered")?;
    let [device, host, request]: [String; 3] = ids.try_into().map_err(|_| "ids")?;
    Ok((request, seq, device, host, pt))
}

/// Opens a sealed outbox state with its data key (the snapshot v1 layout).
pub fn open_state(sealed: &[u8], dek: &[u8]) -> Vec<u8> {
    let nonce: [u8; 12] = sealed[..12].try_into().expect("nonce");
    Aes256Gcm::new_from_slice(dek)
        .expect("dek")
        .decrypt(
            (&nonce).into(),
            Payload {
                msg: &sealed[12..],
                aad: b"goat-offline-outbox-state-v1",
            },
        )
        .expect("open sealed state")
}
