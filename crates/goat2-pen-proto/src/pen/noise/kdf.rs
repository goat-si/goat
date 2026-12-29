//! Pen Noise prologue, invite identifiers, PSK derivations, pairing SAS, and hybrid PQ key derivation.

use crate::pen::identity::encode_b64url;
use crate::pen::wire::ChannelTag;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use zeroize::{Zeroize, Zeroizing};

const PAIR_SAS_PREFIX: &[u8] = b"goat-pair/1 sas";

type HmacSha256 = Hmac<Sha256>;

/// Build the Pen Noise prologue: `P + "/1" || responderNodeId || kind`.
pub fn prologue(channel: ChannelTag, responder_node_id: &str, kind: u8) -> Vec<u8> {
    let prefix = channel.prologue_prefix();
    let mut out = Vec::with_capacity(prefix.len() + responder_node_id.len() + 1);
    out.extend_from_slice(prefix.as_bytes());
    out.extend_from_slice(responder_node_id.as_bytes());
    out.push(kind);
    out
}

fn derive_invite_id(label: &str, secret: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(label.as_bytes());
    hasher.update(secret);
    let sum = hasher.finalize();
    encode_b64url(&sum[..12])
}

/// Join invite id: `b64(SHA-256(P + "/1 invite" || secret)[0..12])`.
pub fn invite_id(channel: ChannelTag, secret: &[u8]) -> String {
    derive_invite_id(&channel.join_invite_label(), secret)
}

/// Service invite id: `b64(SHA-256(P + "/1 service invite" || secret)[0..12])`.
pub fn service_invite_id(channel: ChannelTag, secret: &[u8]) -> String {
    derive_invite_id(&channel.service_invite_label(), secret)
}

/// RFC 5869 HKDF-SHA256 (used by Pen for JoinPSK, ServicePSK, and ML-KEM hybrid keys).
pub(crate) fn hkdf_sha256(
    ikm: &[u8],
    salt: &[u8],
    info: &[u8],
    out_len: usize,
) -> Zeroizing<Vec<u8>> {
    let salt_key = if salt.is_empty() {
        &[0u8; 32][..]
    } else {
        salt
    };
    let Ok(mut extract) = <HmacSha256 as Mac>::new_from_slice(salt_key) else {
        unreachable!("HMAC accepts any key length");
    };
    extract.update(ikm);
    let mut prk = Zeroizing::new([0u8; 32]);
    prk.copy_from_slice(&extract.finalize().into_bytes());

    let mut okm = Zeroizing::new(Vec::with_capacity(out_len));
    let mut prev: Zeroizing<Vec<u8>> = Zeroizing::new(Vec::new());
    let mut counter: u8 = 1;
    while okm.len() < out_len {
        let Ok(mut expand) = <HmacSha256 as Mac>::new_from_slice(prk.as_ref()) else {
            unreachable!("HMAC accepts any key length");
        };
        expand.update(prev.as_ref());
        expand.update(info);
        expand.update(&[counter]);
        let block = expand.finalize().into_bytes();
        let take = (out_len - okm.len()).min(block.len());
        okm.extend_from_slice(&block[..take]);
        prev = Zeroizing::new(block.to_vec());
        counter = counter.wrapping_add(1);
    }
    okm
}

fn derive_psk(secret: &[u8], info: &[u8]) -> Zeroizing<[u8; 32]> {
    let okm = hkdf_sha256(secret, &[], info, 32);
    let mut out = Zeroizing::new([0u8; 32]);
    out.copy_from_slice(&okm[..32]);
    out
}

/// Join PSK: `HKDF-SHA256(ikm = secret, salt = "", info = P + "/1 join psk" || nodeId || noisePub, L = 32)`.
pub fn join_psk(
    channel: ChannelTag,
    secret: &[u8],
    node_id: &str,
    noise_pub: &[u8; 32],
) -> Zeroizing<[u8; 32]> {
    let label = channel.join_psk_label();
    let mut info = Vec::with_capacity(label.len() + node_id.len() + 32);
    info.extend_from_slice(label.as_bytes());
    info.extend_from_slice(node_id.as_bytes());
    info.extend_from_slice(noise_pub);
    derive_psk(secret, &info)
}

/// Service PSK: `HKDF-SHA256(ikm = secret, salt = "", info = P + "/1 service psk" || nodeId || noisePub || name, L = 32)`.
pub fn service_psk(
    channel: ChannelTag,
    secret: &[u8],
    node_id: &str,
    noise_pub: &[u8; 32],
    service_name: &str,
) -> Zeroizing<[u8; 32]> {
    let label = channel.service_psk_label();
    let mut info = Vec::with_capacity(label.len() + node_id.len() + 32 + service_name.len());
    info.extend_from_slice(label.as_bytes());
    info.extend_from_slice(node_id.as_bytes());
    info.extend_from_slice(noise_pub);
    info.extend_from_slice(service_name.as_bytes());
    derive_psk(secret, &info)
}

/// Pairing SAS: `SHA-256("goat-pair/1 sas" || h)`.
pub fn pair_sas(handshake_hash: &[u8; 32]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(PAIR_SAS_PREFIX);
    hasher.update(handshake_hash);
    let sum = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&sum);
    out
}

/// Six-digit pairing code from the first 8 bytes of `sas` (big-endian u64 mod 1,000,000).
pub fn pair_code(sas: &[u8]) -> String {
    let mut buf = [0u8; 8];
    let n_bytes = sas.len().min(8);
    buf[..n_bytes].copy_from_slice(&sas[..n_bytes]);
    let n = u64::from_be_bytes(buf);
    format!("{:06}", n % 1_000_000)
}

/// Derive hybrid transport keys (`pen/internal/session/pq.go:150-165`), explicitly wiping all
/// intermediate key material (`ss`, `k_i2r`, `k_r2i`, `ikm`, `okm`).
pub fn derive_hybrid_keys(
    channel: ChannelTag,
    ss: &mut Zeroizing<[u8; 32]>,
    k_i2r: &[u8; 32],
    k_r2i: &[u8; 32],
    handshake_hash: &[u8; 32],
    ct: &[u8],
) -> (Zeroizing<[u8; 32]>, Zeroizing<[u8; 32]>) {
    let mut ikm = Zeroizing::new(Vec::with_capacity(96));
    ikm.extend_from_slice(ss.as_ref());
    ikm.extend_from_slice(k_i2r);
    ikm.extend_from_slice(k_r2i);
    ss.zeroize();

    let label = channel.hybrid_pq_label();
    let mut info = Vec::with_capacity(label.len() + ct.len());
    info.extend_from_slice(label.as_bytes());
    info.extend_from_slice(ct);

    let okm = hkdf_sha256(ikm.as_ref(), handshake_hash, &info, 64);
    let mut send = Zeroizing::new([0u8; 32]);
    let mut recv = Zeroizing::new([0u8; 32]);
    send.copy_from_slice(&okm[..32]);
    recv.copy_from_slice(&okm[32..64]);
    (send, recv)
}
