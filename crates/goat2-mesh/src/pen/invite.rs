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
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use super::home::PenChannel;
use super::key::decode_key32;

/// v1's pair QR version (pairing.ts PAIR_QR_VERSION).
pub const PAIR_QR_VERSION: u8 = 1;
/// The pair QR version that carries the machine's direct addresses (CONTRACT v1.7 "Pairing QR", pairing.ts
/// PAIR_QR_VERSION_DIRECT). A phone older than it refuses it as an unknown version, so a QR without an address stays
/// version 1.
pub const PAIR_QR_VERSION_DIRECT: u8 = 2;
/// The most direct addresses a version 2 QR carries (pairing.ts PAIR_QR_MAX_DIRECT).
pub const PAIR_QR_MAX_DIRECT: usize = 4;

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
    // HMAC zero-pads a key shorter than the 64-byte SHA-256 block (RFC 2104), so a padded
    // block-size key gives the same output as the short key without a fallible length check.
    let mut extract = <Hmac<Sha256> as hmac::digest::KeyInit>::new(&[0u8; 64].into());
    extract.update(secret.bytes());
    let prk = extract.finalize().into_bytes();
    let mut padded_prk = [0u8; 64];
    padded_prk[..32].copy_from_slice(&prk);
    let mut expand = <Hmac<Sha256> as hmac::digest::KeyInit>::new(&padded_prk.into());
    expand.update(format!("{}/1 service psk{node_id}", channel.proto()).as_bytes());
    expand.update(node_noise_pub);
    expand.update(name.as_bytes());
    expand.update(&[1]);
    expand.finalize().into_bytes().into()
}

/// The six-digit code both screens show: the first 8 bytes of the sas, big-endian, modulo 1,000,000 (PairCode).
pub fn pair_code(sas: &[u8; 32]) -> String {
    let [b0, b1, b2, b3, b4, b5, b6, b7, ..] = *sas;
    let n = u64::from_be_bytes([b0, b1, b2, b3, b4, b5, b6, b7]);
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
    #[error("a pair QR names at most four direct addresses")]
    DirectCount,
    #[error(
        "a direct address must be a private (RFC 1918, fc00::/7) or Tailscale (100.64.0.0/10) IP without a zone"
    )]
    Direct,
    #[error("a direct address needs a port 1 to 65535")]
    DirectPort,
    #[error("a direct address is named twice")]
    DirectDuplicate,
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
    if !(1..=2).contains(&relays.len()) {
        return Err(PairQrError::RelayCount);
    }
    let mut out = qr_head(
        PAIR_QR_VERSION,
        node_id,
        node_noise_pub,
        secret,
        expires_at_secs,
    )?;
    push_relays(&mut out, relays)?;
    Ok(out)
}

/// The 86 bytes both versions start with: version, node id (16 bytes), the node's Noise key (32), S (32) and the
/// expiry (u32 seconds, big-endian).
fn qr_head(
    version: u8,
    node_id: &str,
    node_noise_pub: &[u8; 32],
    secret: &InviteSecret,
    expires_at_secs: u32,
) -> Result<Vec<u8>, PairQrError> {
    let id = base32_decode(node_id).ok_or(PairQrError::NodeId)?;
    // v1's decoder refuses these (pairing.ts decodePairQr: server-key, relay-duplicate): never show a QR every phone
    // refuses (cc-03 review of 59980607fed, P3)
    if node_noise_pub == &[0u8; 32] {
        return Err(PairQrError::NodeKey);
    }
    let mut out = Vec::with_capacity(86 + 2 * 65 + 1 + PAIR_QR_MAX_DIRECT * 19);
    out.push(version);
    out.extend_from_slice(&id);
    out.extend_from_slice(node_noise_pub);
    out.extend_from_slice(secret.bytes());
    out.extend_from_slice(&expires_at_secs.to_be_bytes());
    Ok(out)
}

/// The relay count and each relay as length + ASCII, in v1's normal form (at most two, checked by the caller).
fn push_relays(out: &mut Vec<u8>, relays: &[&str]) -> Result<(), PairQrError> {
    let relays: Vec<String> = relays
        .iter()
        .map(|r| normalize_relay(r).ok_or(PairQrError::Relay))
        .collect::<Result<_, _>>()?;
    if relays.len() == 2 && relays[0] == relays[1] {
        return Err(PairQrError::RelayDuplicate);
    }
    out.push(relays.len() as u8);
    for r in &relays {
        out.push(r.len() as u8);
        out.extend_from_slice(r.as_bytes());
    }
    Ok(())
}

/// The pair QR with the machine's direct addresses (CONTRACT v1.7 "Pairing QR"). Without an address it is exactly
/// [pair_qr]'s version 1, which every phone reads. With one it is version 2: v1's head, 0 to 2 relays, the address count
/// and each address as its family (4 or 6), its bytes and its port (big-endian). The addresses are hints: a session on
/// one still needs the Noise handshake with the node's key and the invite's psk.
pub fn pair_qr_direct(
    node_id: &str,
    node_noise_pub: &[u8; 32],
    secret: &InviteSecret,
    expires_at_secs: u32,
    relays: &[&str],
    direct: &[SocketAddr],
) -> Result<Vec<u8>, PairQrError> {
    if direct.is_empty() {
        return pair_qr(node_id, node_noise_pub, secret, expires_at_secs, relays);
    }
    if direct.len() > PAIR_QR_MAX_DIRECT {
        return Err(PairQrError::DirectCount);
    }
    if relays.len() > 2 {
        return Err(PairQrError::RelayCount);
    }
    let mut seen: Vec<SocketAddr> = Vec::with_capacity(direct.len());
    for a in direct {
        if !qr_dialable(a) {
            return Err(PairQrError::Direct);
        }
        if a.port() == 0 {
            return Err(PairQrError::DirectPort);
        }
        if seen.contains(a) {
            return Err(PairQrError::DirectDuplicate);
        }
        seen.push(*a);
    }
    let mut out = qr_head(
        PAIR_QR_VERSION_DIRECT,
        node_id,
        node_noise_pub,
        secret,
        expires_at_secs,
    )?;
    push_relays(&mut out, relays)?;
    out.push(direct.len() as u8);
    for a in direct {
        match a.ip() {
            IpAddr::V4(ip) => {
                out.push(4);
                out.extend_from_slice(&ip.octets());
            }
            IpAddr::V6(ip) => {
                out.push(6);
                out.extend_from_slice(&ip.octets());
            }
        }
        out.extend_from_slice(&a.port().to_be_bytes());
    }
    Ok(out)
}

/// 100.64.0.0/10: Tailscale's IPv4 range (RFC 6598 shared address space).
fn tailscale_v4(ip: &Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    a == 100 && (b & 0xc0) == 64
}

/// fd7a:115c:a1e0::/48: Tailscale's IPv6 range.
fn tailscale_v6(ip: &Ipv6Addr) -> bool {
    let s = ip.segments();
    s[0] == 0xfd7a && s[1] == 0x115c && s[2] == 0xa1e0
}

/// An address a phone dials as a direct candidate (pen/internal/phoneoracle DialableDirectIP; pairing.ts directAddressAllowed):
/// RFC 1918, 100.64.0.0/10 or fc00::/7, never with an IPv6 zone or flow label.
fn qr_dialable(a: &SocketAddr) -> bool {
    match a {
        SocketAddr::V4(a) => a.ip().is_private() || tailscale_v4(a.ip()),
        SocketAddr::V6(a) => {
            a.scope_id() == 0 && a.flowinfo() == 0 && (a.ip().segments()[0] & 0xfe00) == 0xfc00
        }
    }
}

/// The direct addresses a pair QR carries, from the node's candidates (the service.invite answer, canonical ip:port):
/// only those a phone may dial, each once, Tailscale IPv4 first, then Tailscale IPv6, then the LAN, at most
/// [PAIR_QR_MAX_DIRECT]. Public addresses never go into a QR.
pub fn qr_direct_addrs(candidates: &[String]) -> Vec<SocketAddr> {
    let rank = |a: &SocketAddr| match a.ip() {
        IpAddr::V4(ip) if tailscale_v4(&ip) => 0,
        IpAddr::V6(ip) if tailscale_v6(&ip) => 1,
        IpAddr::V4(_) => 2,
        IpAddr::V6(_) => 3,
    };
    let mut out: Vec<SocketAddr> = Vec::new();
    for c in candidates {
        let Ok(a) = c.parse::<SocketAddr>() else {
            continue;
        };
        if a.to_string() == *c && a.port() != 0 && qr_dialable(&a) && !out.contains(&a) {
            out.push(a);
        }
    }
    out.sort_by_key(rank);
    out.truncate(PAIR_QR_MAX_DIRECT);
    out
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
    // pairing.ts HOST: dot-separated labels of 1 to 63 of a-z 0-9 -, never starting or ending with -
    let label_ok = |l: &str| {
        (1..=63).contains(&l.len())
            && l.bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
            && !l.starts_with('-')
            && !l.ends_with('-')
    };
    let ok = !host.is_empty() && host.split('.').all(label_ok);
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
    if bits != 0 {
        return None;
    }
    out.try_into().ok()
}

#[cfg(test)]
#[path = "invite_tests.rs"]
mod tests;
