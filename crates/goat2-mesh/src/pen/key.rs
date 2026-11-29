//! 32-byte values as 43 canonical base64url characters, and service names.
//! Ported from v1 `packages/pen-protocol/src/service.ts:23-41` @ 916b5ccc1b2.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rand::RngCore as _;

/// 43 canonical base64url characters that decode to 32 bytes, or None (service.ts:29-34).
pub fn decode_key32(text: &str) -> Option<[u8; 32]> {
    if text.len() != 43
        || !text
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
    {
        return None;
    }
    let bytes = URL_SAFE_NO_PAD.decode(text).ok()?;
    let out: [u8; 32] = bytes.try_into().ok()?;
    (URL_SAFE_NO_PAD.encode(out) == text).then_some(out)
}

pub fn encode_key32(bytes: &[u8; 32]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// 1 to 32 of `a-z 0-9 -`, starting with a letter, never `pen` (service.ts:26, 40-42).
pub fn valid_service_name(name: &str) -> bool {
    let b = name.as_bytes();
    !b.is_empty()
        && b.len() <= 32
        && b[0].is_ascii_lowercase()
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
        && name != "pen"
}

/// The registration key K: 32 random bytes made for one run, kept only in memory (CONTRACT "Registration").
#[derive(Clone)]
pub struct ServiceKey([u8; 32]);

impl ServiceKey {
    pub fn random() -> Self {
        let mut k = [0u8; 32];
        rand::rng().fill_bytes(&mut k);
        Self(k)
    }

    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub fn bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub(crate) fn text(&self) -> String {
        encode_key32(&self.0)
    }
}

impl std::fmt::Debug for ServiceKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ServiceKey(..)") // never print K
    }
}
