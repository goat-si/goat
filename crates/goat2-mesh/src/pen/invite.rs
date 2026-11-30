//! Pen 2 service invites, the program's side (pen/protocol/CONTRACT.md "Service invites"; Go
//! pen/internal/session/session.go ServiceInviteID, ServicePSK, PairSAS, PairCode, and v1's pair QR
//! packages/pen-protocol/src/client/pairing.ts:105-118 @ 916b5ccc1b2). The host makes an invite from a fresh
//! 32-byte secret S: it registers the invite id I and psk P on its registration (service.invite) and shows S in a QR;
//! the phone derives the same I and P from S. The labels carry the channel's protocol tag, so a Dev QR never pairs
//! with a release node (R-A: never v1's "pen/1" labels).

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, Mac as _};
use rand::RngCore as _;
use sha2::{Digest as _, Sha256};

use super::home::PenChannel;
use super::key::decode_key32;

/// v1's pair QR version (pairing.ts PAIR_QR_VERSION).
pub const PAIR_QR_VERSION: u8 = 1;

/// An invite's secret S. Its Debug never shows the bytes, it is not Clone, and it is zeroed when dropped: S pairs a
/// phone with this machine.
pub struct InviteSecret([u8; 32]);

impl Drop for InviteSecret {
    fn drop(&mut self) {
        for b in self.0.iter_mut() {
            // volatile, so the zeroing is not dropped as a dead store
            // SAFETY: b is a valid, aligned, exclusive reference to a u8 of this array.
            unsafe { std::ptr::write_volatile(b, 0) };
        }
    }
}

impl InviteSecret {
    pub fn random() -> Self {
        let mut s = [0u8; 32];
        rand::rng().fill_bytes(&mut s);
        Self(s)
    }
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }
    pub fn bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl std::fmt::Debug for InviteSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("InviteSecret(<redacted>)")
    }
}

/// I = base64url(SHA-256(proto "/1 service invite" || S)[0..12]) (session.go ServiceInviteID).
pub fn invite_id(channel: PenChannel, secret: &InviteSecret) -> String {
    let mut h = Sha256::new();
    h.update(format!("{}/1 service invite", channel.proto()).as_bytes());
    h.update(secret.bytes());
    URL_SAFE_NO_PAD.encode(&h.finalize()[..12])
}

/// P = HKDF-SHA256(S, salt empty, info proto "/1 service psk" || nodeId || noisePub || name, 32) (session.go
/// ServicePSK). One HKDF block: PRK = HMAC(zeros, S); P = HMAC(PRK, info || 0x01).
pub fn invite_psk(
    channel: PenChannel,
    secret: &InviteSecret,
    node_id: &str,
    node_noise_pub: &[u8; 32],
    name: &str,
) -> [u8; 32] {
    let mut extract = <Hmac<Sha256>>::new_from_slice(&[0u8; 32]).expect("any key length");
    extract.update(secret.bytes());
    let prk = extract.finalize().into_bytes();
    let mut expand = <Hmac<Sha256>>::new_from_slice(&prk).expect("any key length");
    expand.update(format!("{}/1 service psk{node_id}", channel.proto()).as_bytes());
    expand.update(node_noise_pub);
    expand.update(name.as_bytes());
    expand.update(&[1]);
    expand.finalize().into_bytes().into()
}

/// The six-digit code both screens show: the first 8 bytes of the sas, big-endian, modulo 1,000,000 (PairCode).
pub fn pair_code(sas: &[u8; 32]) -> String {
    let n = u64::from_be_bytes(sas[..8].try_into().expect("8 bytes"));
    format!("{:06}", n % 1_000_000)
}

/// The code from a pairing delivery's sas text (43 canonical base64url characters), or None.
pub fn pair_code_from_sas(sas_text: &str) -> Option<String> {
    decode_key32(sas_text).map(|sas| pair_code(&sas))
}

/// Why a pair QR cannot be made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PairQrError {
    #[error("the node id is not 26 base32 characters")]
    NodeId,
    #[error("a pair QR names one or two relays")]
    RelayCount,
    #[error("a relay must be https or wss on port 443 with no path, 1 to 64 bytes")]
    Relay,
    #[error("a relay is named twice")]
    RelayDuplicate,
    #[error("the node's Noise key is all zeros")]
    NodeKey,
}

/// v1's pair QR payload (pairing.ts encodePairQr): version, node id (16 bytes), the node's Noise key (32), S (32),
/// expiry (u32 seconds, big-endian), the relay count and each relay as length + ASCII. The node id is the 26-character
/// base32 text decoded to its 16 bytes.
pub fn pair_qr(
    node_id: &str,
    node_noise_pub: &[u8; 32],
    secret: &InviteSecret,
    expires_at_secs: u32,
    relays: &[&str],
) -> Result<Vec<u8>, PairQrError> {
    let id = base32_decode(node_id).ok_or(PairQrError::NodeId)?;
    // v1's decoder refuses these (pairing.ts decodePairQr: server-key, relay-duplicate): never show a QR every phone
    // refuses (cc-03 review of 59980607fed, P3)
    if node_noise_pub == &[0u8; 32] {
        return Err(PairQrError::NodeKey);
    }
    if !(1..=2).contains(&relays.len()) {
        return Err(PairQrError::RelayCount);
    }
    let relays: Vec<String> = relays
        .iter()
        .map(|r| normalize_relay(r).ok_or(PairQrError::Relay))
        .collect::<Result<_, _>>()?;
    if relays.len() == 2 && relays[0] == relays[1] {
        return Err(PairQrError::RelayDuplicate);
    }
    let mut out = Vec::with_capacity(86 + relays.iter().map(|r| 1 + r.len()).sum::<usize>());
    out.push(PAIR_QR_VERSION);
    out.extend_from_slice(&id);
    out.extend_from_slice(node_noise_pub);
    out.extend_from_slice(secret.bytes());
    out.extend_from_slice(&expires_at_secs.to_be_bytes());
    out.push(relays.len() as u8);
    for r in &relays {
        out.push(r.len() as u8);
        out.extend_from_slice(r.as_bytes());
    }
    Ok(out)
}

/// The QR text: "<scheme>://pair?pen=" and the payload as unpadded base64url (pairing.ts payloadOf). The scheme is
/// one the phone build accepts (v1 PAIR_LINK_SCHEMES).
pub fn pair_link(scheme: &str, payload: &[u8]) -> String {
    format!("{scheme}://pair?pen={}", URL_SAFE_NO_PAD.encode(payload))
}

/// A relay as v1's normalizeRelayOrigin keeps it: https or wss (any case), a host (lowercased), port 443 or none
/// (dropped), no path, query or credentials; the result 1 to 64 bytes (pairing.ts:73-89, 166-175). None otherwise.
fn normalize_relay(r: &str) -> Option<String> {
    let lower = r.to_ascii_lowercase();
    let (scheme, rest) = if let Some(rest) = lower.strip_prefix("https://") {
        ("https://", rest)
    } else {
        ("wss://", lower.strip_prefix("wss://")?)
    };
    let host = rest.strip_suffix(":443").unwrap_or(rest);
    let ok = !host.is_empty()
        && host
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'-'));
    let out = format!("{scheme}{host}");
    (ok && (1..=64).contains(&out.len())).then_some(out)
}

/// RFC 4648 lowercase base32 without padding: 26 characters to 16 bytes, canonical only.
fn base32_decode(text: &str) -> Option<[u8; 16]> {
    if text.len() != 26 {
        return None;
    }
    let mut bits: u64 = 0;
    let mut nbits = 0u32;
    let mut out = Vec::with_capacity(16);
    for c in text.bytes() {
        let v = match c {
            b'a'..=b'z' => c - b'a',
            b'2'..=b'7' => c - b'2' + 26,
            _ => return None,
        };
        bits = (bits << 5) | u64::from(v);
        nbits += 5;
        if nbits >= 8 {
            nbits -= 8;
            out.push((bits >> nbits) as u8);
            bits &= (1 << nbits) - 1;
        }
    }
    // 26 * 5 = 130 bits: 16 bytes and 2 leftover bits, which must be zero in canonical text
    (out.len() == 16 && bits == 0).then(|| out.try_into().expect("16 bytes"))
}

#[cfg(test)]
#[path = "invite_tests.rs"]
mod tests;
