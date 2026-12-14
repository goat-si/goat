//! Pen 2 identities: Ed25519 signing keys, X25519 Noise static keys, nodeId, fingerprint,
//! mobile phone identity derivation, and RFC 7748 public-key validation.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use data_encoding::BASE32_NOPAD;
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use sha2::{Digest, Sha256};
use thiserror::Error;
use x25519_dalek::{PublicKey as X25519PublicKey, StaticSecret};
use zeroize::{Zeroize, Zeroizing};

/// Domain separator for deriving a phone's Ed25519 signing seed from its 32-byte Noise private key
/// (`pen/mobile/mobile.go:72`).
pub const PHONE_SIGNING_SEED_PREFIX: &[u8] = b"goat2-pen mobile signing seed v1\0";

/// Libsodium Curve25519 low-order point blacklist (`pen/internal/ident/x25519.go:12-20`).
pub const LOW_ORDER_X25519: [[u8; 32]; 7] = [
    [0u8; 32],
    [
        1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0,
    ],
    [
        0xe0, 0xeb, 0x7a, 0x7c, 0x3b, 0x41, 0xb8, 0xae, 0x16, 0x56, 0xe3, 0xfa, 0xf1, 0x9f, 0xc4,
        0x6a, 0xda, 0x09, 0x8d, 0xeb, 0x9c, 0x32, 0xb1, 0xfd, 0x86, 0x62, 0x05, 0x16, 0x5f, 0x49,
        0xb8, 0x00,
    ],
    [
        0x5f, 0x9c, 0x95, 0xbc, 0xa3, 0x50, 0x8c, 0x24, 0xb1, 0xd0, 0xb1, 0x55, 0x9c, 0x83, 0xef,
        0x5b, 0x04, 0x44, 0x5c, 0xc4, 0x58, 0x1c, 0x8e, 0x86, 0xd8, 0x22, 0x4e, 0xdd, 0xd0, 0x9f,
        0x11, 0x57,
    ],
    [
        0xec, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0x7f,
    ],
    [
        0xed, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0x7f,
    ],
    [
        0xee, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0x7f,
    ],
];

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum IdentityError {
    #[error("pen identity: bad key length")]
    BadKeyLength,
    #[error("pen identity: invalid base64url encoding")]
    InvalidBase64,
    #[error("pen identity: rejected X25519 public key")]
    InvalidX25519Public,
    #[error("pen identity: all-zero X25519 shared secret")]
    AllZeroSharedSecret,
    #[error("pen identity: Ed25519 key error")]
    Ed25519Key,
    #[error("pen identity: Ed25519 signature verification failed")]
    InvalidSignature,
    #[error("pen identity: OS CSPRNG failed")]
    RngFailed,
}

/// Fill `buf` from `ring::rand::SystemRandom`, failing closed on OS RNG failure.
pub fn fill_random(buf: &mut [u8]) -> Result<(), IdentityError> {
    let rng = SystemRandom::new();
    rng.fill(buf).map_err(|_| IdentityError::RngFailed)
}

/// Canonical unpadded base64url encoding.
pub fn encode_b64url(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Canonical unpadded base64url decoding (rejects padding and non-zero trailing bits).
pub fn decode_b64url(s: &str) -> Result<Vec<u8>, IdentityError> {
    URL_SAFE_NO_PAD
        .decode(s)
        .map_err(|_| IdentityError::InvalidBase64)
}

/// Decode a canonical 32-byte base64url key (exactly 43 chars).
pub fn decode_key_32(s: &str) -> Result<[u8; 32], IdentityError> {
    if s.len() != 43 {
        return Err(IdentityError::BadKeyLength);
    }
    let bytes = decode_b64url(s)?;
    let arr: [u8; 32] = bytes
        .try_into()
        .map_err(|_| IdentityError::BadKeyLength)?;
    Ok(arr)
}

/// RFC 4648 lowercase unpadded base32 of `SHA-256(b)[0..16]` (26 chars).
pub fn base32_id(bytes: &[u8]) -> String {
    let sum = Sha256::digest(bytes);
    BASE32_NOPAD.encode(&sum[..16]).to_ascii_lowercase()
}

/// Derive a Pen 2 `nodeId` from a 32-byte Ed25519 public key.
pub fn node_id(sign_pub: &[u8; 32]) -> String {
    base32_id(sign_pub)
}

/// Fingerprint: first 20 bytes of `SHA-256(noise_pub)` as 10 uppercase 4-hex-digit groups.
pub fn fingerprint(noise_pub: &[u8; 32]) -> String {
    let sum = Sha256::digest(noise_pub);
    let mut out = String::with_capacity(49);
    for (idx, chunk) in sum[..20].chunks_exact(2).enumerate() {
        if idx > 0 {
            out.push(' ');
        }
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{:02X}{:02X}", chunk[0], chunk[1]);
    }
    out
}

/// Returns `true` iff `k` is a canonical, non-low-order 32-byte X25519 public key
/// (`pen/internal/ident/x25519.go:23-28`).
pub fn valid_x25519_public(k: &[u8]) -> bool {
    if k.len() != 32 {
        return false;
    }
    if (k[31] & 0x80) != 0 {
        return false;
    }
    if x25519_at_least_p(k) {
        return false;
    }
    !x25519_low_order(k)
}

fn x25519_at_least_p(k: &[u8]) -> bool {
    if k[31] > 0x7f {
        return true;
    }
    if k[31] < 0x7f {
        return false;
    }
    for i in (1..=30).rev() {
        if k[i] != 0xff {
            return false;
        }
    }
    k[0] >= 0xed
}

fn x25519_low_order(k: &[u8]) -> bool {
    for banned in &LOW_ORDER_X25519 {
        let mut diff = 0u8;
        for j in 0..32 {
            diff |= k[j] ^ banned[j];
        }
        if diff == 0 {
            return true;
        }
    }
    false
}

/// Constant-time check whether a 32-byte X25519 shared secret is all zero.
pub fn shared_secret_all_zero(shared: &[u8]) -> bool {
    if shared.len() != 32 {
        return true;
    }
    let mut acc = 0u8;
    for &b in shared {
        acc |= b;
    }
    acc == 0
}

/// Derive the X25519 public key from a 32-byte private key.
pub fn x25519_public_from_private(priv_bytes: &[u8; 32]) -> [u8; 32] {
    let secret = StaticSecret::from(*priv_bytes);
    X25519PublicKey::from(&secret).to_bytes()
}

/// Perform Pen X25519 DH with RFC 7748 public-key validation and all-zero shared-secret rejection.
pub fn x25519_dh(
    priv_bytes: &[u8; 32],
    peer_pub: &[u8],
) -> Result<Zeroizing<[u8; 32]>, IdentityError> {
    if !valid_x25519_public(peer_pub) {
        return Err(IdentityError::InvalidX25519Public);
    }
    let peer_arr: [u8; 32] = peer_pub
        .try_into()
        .map_err(|_| IdentityError::InvalidX25519Public)?;
    let secret = StaticSecret::from(*priv_bytes);
    let shared = secret.diffie_hellman(&X25519PublicKey::from(peer_arr));
    let out = Zeroizing::new(shared.to_bytes());
    if shared_secret_all_zero(out.as_ref()) {
        return Err(IdentityError::AllZeroSharedSecret);
    }
    Ok(out)
}

/// Returns `true` iff `s` is 26 characters of `[a-z2-7]`.
pub fn valid_node_id(s: &str) -> bool {
    s.len() == 26
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || (b'2'..=b'7').contains(&c))
}

/// Returns `true` iff `s` is 1..=32 characters of `[a-z0-9-_.]`, starting with `[a-z0-9]`.
pub fn valid_node_name(s: &str) -> bool {
    if s.is_empty() || s.len() > 32 {
        return false;
    }
    for (i, c) in s.bytes().enumerate() {
        let alnum = c.is_ascii_lowercase() || c.is_ascii_digit();
        if i == 0 && !alnum {
            return false;
        }
        if !alnum && c != b'-' && c != b'_' && c != b'.' {
            return false;
        }
    }
    true
}

/// Returns `true` iff `s` is 1..=32 characters of `[a-z0-9-]`, starting with `[a-z]`, never `"pen"`.
pub fn valid_service_name(s: &str) -> bool {
    if s.is_empty() || s.len() > 32 || s == "pen" {
        return false;
    }
    for (i, c) in s.bytes().enumerate() {
        if i == 0 && !c.is_ascii_lowercase() {
            return false;
        }
        if !c.is_ascii_lowercase() && !c.is_ascii_digit() && c != b'-' {
            return false;
        }
    }
    true
}

/// A Pen 2 node or phone identity holding both Ed25519 signing and X25519 Noise static keys.
/// Secret key material is wiped on drop.
pub struct PenIdentity {
    sign_seed: Zeroizing<[u8; 32]>,
    sign_pub: [u8; 32],
    noise_priv: Zeroizing<[u8; 32]>,
    noise_pub: [u8; 32],
}

impl std::fmt::Debug for PenIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PenIdentity")
            .field("node_id", &self.node_id())
            .field("noise_pub", &self.noise_pub_b64())
            .finish_non_exhaustive()
    }
}

impl PenIdentity {
    /// Generate a fresh random identity using `ring::rand::SystemRandom`.
    pub fn generate() -> Result<Self, IdentityError> {
        let mut sign_seed = Zeroizing::new([0u8; 32]);
        let mut noise_priv = Zeroizing::new([0u8; 32]);
        fill_random(sign_seed.as_mut())?;
        fill_random(noise_priv.as_mut())?;
        Self::from_seeds(*sign_seed, *noise_priv)
    }

    /// Reconstruct an identity from its raw 32-byte Ed25519 seed and 32-byte X25519 private key.
    pub fn from_seeds(sign_seed: [u8; 32], noise_priv: [u8; 32]) -> Result<Self, IdentityError> {
        let kp = Ed25519KeyPair::from_seed_unchecked(&sign_seed)
            .map_err(|_| IdentityError::Ed25519Key)?;
        let sign_pub: [u8; 32] = kp
            .public_key()
            .as_ref()
            .try_into()
            .map_err(|_| IdentityError::Ed25519Key)?;
        let noise_pub = x25519_public_from_private(&noise_priv);
        Ok(Self {
            sign_seed: Zeroizing::new(sign_seed),
            sign_pub,
            noise_priv: Zeroizing::new(noise_priv),
            noise_pub,
        })
    }

    /// Derive a mobile phone identity from a raw (unclamped) 32-byte X25519 private key alone,
    /// matching `pen/mobile/mobile.go:67-79`.
    pub fn from_phone_noise_key(noise_priv: [u8; 32]) -> Result<Self, IdentityError> {
        let mut hasher = Sha256::new();
        hasher.update(PHONE_SIGNING_SEED_PREFIX);
        hasher.update(noise_priv);
        let mut seed = [0u8; 32];
        seed.copy_from_slice(&hasher.finalize());
        let res = Self::from_seeds(seed, noise_priv);
        seed.zeroize();
        res
    }

    /// Reconstruct from a 64-byte secret (`sign_seed || noise_priv`).
    pub fn from_secret_64(secret: &[u8]) -> Result<Self, IdentityError> {
        if secret.len() != 64 {
            return Err(IdentityError::BadKeyLength);
        }
        let mut sign_seed = [0u8; 32];
        let mut noise_priv = [0u8; 32];
        sign_seed.copy_from_slice(&secret[..32]);
        noise_priv.copy_from_slice(&secret[32..]);
        let res = Self::from_seeds(sign_seed, noise_priv);
        sign_seed.zeroize();
        noise_priv.zeroize();
        res
    }

    pub fn sign_seed(&self) -> &[u8; 32] {
        &self.sign_seed
    }

    pub fn sign_pub(&self) -> &[u8; 32] {
        &self.sign_pub
    }

    pub fn noise_priv(&self) -> &[u8; 32] {
        &self.noise_priv
    }

    pub fn noise_pub(&self) -> &[u8; 32] {
        &self.noise_pub
    }

    pub fn sign_pub_b64(&self) -> String {
        encode_b64url(&self.sign_pub)
    }

    pub fn noise_pub_b64(&self) -> String {
        encode_b64url(&self.noise_pub)
    }

    pub fn noise_priv_b64(&self) -> Zeroizing<String> {
        Zeroizing::new(encode_b64url(self.noise_priv.as_ref()))
    }

    pub fn node_id(&self) -> String {
        node_id(&self.sign_pub)
    }

    pub fn fingerprint(&self) -> String {
        fingerprint(&self.noise_pub)
    }

    /// Sign `msg` with this identity's Ed25519 private key.
    pub fn sign_ed25519(&self, msg: &[u8]) -> Result<[u8; 64], IdentityError> {
        let kp = Ed25519KeyPair::from_seed_unchecked(self.sign_seed.as_ref())
            .map_err(|_| IdentityError::Ed25519Key)?;
        let sig = kp.sign(msg);
        sig.as_ref()
            .try_into()
            .map_err(|_| IdentityError::Ed25519Key)
    }
}

/// Verify an Ed25519 signature over `msg` under `sign_pub`.
pub fn verify_ed25519(sign_pub: &[u8; 32], msg: &[u8], sig: &[u8]) -> Result<(), IdentityError> {
    if sig.len() != 64 {
        return Err(IdentityError::InvalidSignature);
    }
    UnparsedPublicKey::new(&ED25519, sign_pub)
        .verify(msg, sig)
        .map_err(|_| IdentityError::InvalidSignature)
}
