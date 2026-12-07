//! Post-quantum half of release verification (lane R4-PQ-1): FIPS 204 ML-DSA-65 over the exact
//! `SHA256SUMS` bytes, published as `SHA256SUMS.mldsa65.sig` beside the unchanged Ed25519
//! `SHA256SUMS.sig`. Hosts released before this slice never ask for the new file, so they keep
//! updating on Ed25519 alone; a host that trusts an ML-DSA-65 key needs BOTH signatures.
//!
//! Trust anchor: [EMBEDDED_RELEASE_MLDSA65_PUBLIC_KEY_PEM] is compiled into the binary, so it can
//! be neither deleted beside the binary nor replaced from the environment. A key given on the command
//! line or through `GOAT2_RELEASE_MLDSA65_PUBLIC_KEY_PATH` is honoured only by local builds (no
//! release channel); shipped builds refuse it. Policy ([required_key]):
//!
//! | build | embedded key | rule |
//! |---|---|---|
//! | any shipped build | present | Ed25519 AND ML-DSA-65 |
//! | stable | absent | refuse every update |
//! | nightly | absent | Ed25519 only (nightlies built before the release key exists) |
//! | local build | override given / embedded present / neither | that key / the embedded key / Ed25519 only |
//!
//! Formats are strict: the key is one SPKI PEM block (OID 2.16.840.1.101.3.4.3.18, no parameters,
//! 1952-byte key), the signature file is the canonical padded base64 of the 3309-byte signature with at
//! most one trailing newline. ML-DSA signs with the FIPS 204 context [SHA256SUMS_CONTEXT].

use super::release_source::Channel;
use base64::Engine as _;
use ml_dsa::{EncodedSignature, EncodedVerifyingKey, MlDsa65, Signature, VerifyingKey};

/// The ML-DSA-65 signature of `SHA256SUMS`, published beside it.
pub const SIGNATURE_FILE: &str = "SHA256SUMS.mldsa65.sig";
/// FIPS 204 context string: binds a signature to "this is a GOAT 2 release SHA256SUMS, format v1".
/// Mirrored by `scripts/release/release-types.ts` `RELEASE_MLDSA65_CONTEXT`.
pub const SHA256SUMS_CONTEXT: &[u8] = b"goat2-release-sha256sums-v1";
/// `--mldsa65-public-key` / this variable: local builds only.
pub const PUBLIC_KEY_PATH_ENV: &str = "GOAT2_RELEASE_MLDSA65_PUBLIC_KEY_PATH";

/// The release ML-DSA-65 public key every build of this commit trusts. None until the owner commits
/// the release key (`release-mldsa65-public-key.pem` here, read with `include_str!`); the release
/// workflow signs with ML-DSA-65 exactly when this file is committed
/// (`scripts/release/release-types.ts` `RELEASE_MLDSA65_PUBLIC_KEY_REPO_PATH`).
pub const EMBEDDED_RELEASE_MLDSA65_PUBLIC_KEY_PEM: Option<&str> = None;

pub const PUBLIC_KEY_BYTES: usize = 1952;
pub const SIGNATURE_BYTES: usize = 3309;
/// Bound for the signature file: 4412 base64 characters plus a newline, with room to spare.
pub const MAX_SIGNATURE_FILE_BYTES: u64 = 8 * 1024;
/// Bound for a public key file: a 1974-byte DER as PEM is about 2.7 KiB.
pub const MAX_PUBLIC_KEY_FILE_BYTES: u64 = 8 * 1024;

/// DER prefix of a SubjectPublicKeyInfo holding a 1952-byte ML-DSA-65 key (RFC 9881): SEQUENCE(1970)
/// { SEQUENCE(11) { OID 2.16.840.1.101.3.4.3.18 } (no parameters), BIT STRING(1953) with 0 unused bits }.
const SPKI_PREFIX: [u8; 22] = [
    0x30, 0x82, 0x07, 0xb2, 0x30, 0x0b, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x03,
    0x12, 0x03, 0x82, 0x07, 0xa1, 0x00,
];

/// A trusted ML-DSA-65 release key.
pub struct ReleaseKey(Box<VerifyingKey<MlDsa65>>);

impl std::fmt::Debug for ReleaseKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ReleaseKey(ML-DSA-65)")
    }
}

fn canonical_base64(text: &str) -> Option<Vec<u8>> {
    // STANDARD: padded, rejects non-canonical trailing bits; no whitespace inside.
    base64::engine::general_purpose::STANDARD.decode(text).ok()
}

/// Parses one SPKI PEM block holding an ML-DSA-65 public key; anything else is an error.
pub fn parse_public_key_pem(raw: &[u8]) -> Result<ReleaseKey, String> {
    const BAD: &str = "invalid ML-DSA-65 release public key";
    let text = std::str::from_utf8(raw).map_err(|_| BAD.to_owned())?;
    let text = text.trim_matches(|c| c == '\n' || c == '\r');
    let body = text
        .strip_prefix("-----BEGIN PUBLIC KEY-----")
        .and_then(|rest| rest.strip_suffix("-----END PUBLIC KEY-----"))
        .ok_or(BAD)?;
    let mut compact = String::with_capacity(body.len());
    for line in body.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if !line
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
        {
            return Err(BAD.into());
        }
        compact.push_str(line);
    }
    let der = canonical_base64(&compact).ok_or(BAD)?;
    if der.len() != SPKI_PREFIX.len() + PUBLIC_KEY_BYTES || !der.starts_with(&SPKI_PREFIX) {
        return Err(BAD.into());
    }
    let encoded = EncodedVerifyingKey::<MlDsa65>::try_from(&der[SPKI_PREFIX.len()..])
        .map_err(|_| BAD.to_owned())?;
    Ok(ReleaseKey(Box::new(VerifyingKey::decode(&encoded))))
}

/// Decodes a signature file: canonical padded base64 of exactly 3309 bytes, at most one trailing
/// newline (`\n` or `\r\n`), nothing else.
pub fn decode_signature_file(raw: &[u8]) -> Result<Vec<u8>, String> {
    const BAD: &str = "invalid ML-DSA-65 release signature";
    if raw.len() as u64 > MAX_SIGNATURE_FILE_BYTES {
        return Err(BAD.into());
    }
    let text = std::str::from_utf8(raw).map_err(|_| BAD.to_owned())?;
    let text = text
        .strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))
        .unwrap_or(text);
    let bytes = canonical_base64(text).ok_or(BAD)?;
    if bytes.len() != SIGNATURE_BYTES {
        return Err(BAD.into());
    }
    Ok(bytes)
}

/// Verifies an ML-DSA-65 signature file over the exact `SHA256SUMS` bytes with the release context.
pub fn verify_sums(sums: &[u8], signature_file: &[u8], key: &ReleaseKey) -> Result<(), String> {
    let bytes = decode_signature_file(signature_file)?;
    let encoded = EncodedSignature::<MlDsa65>::try_from(bytes.as_slice())
        .map_err(|_| "invalid ML-DSA-65 release signature".to_owned())?;
    let signature =
        Signature::<MlDsa65>::decode(&encoded).ok_or("invalid ML-DSA-65 release signature")?;
    if key
        .0
        .verify_with_context(sums, SHA256SUMS_CONTEXT, &signature)
    {
        Ok(())
    } else {
        Err("release ML-DSA-65 signature verification failed".into())
    }
}

/// The ML-DSA-65 key an update must verify with, or None when this build may update on Ed25519 alone.
/// `channel` is `release_source::channel_of` of the running build; `override_key` is the bytes of a
/// key given by `--mldsa65-public-key` or [PUBLIC_KEY_PATH_ENV].
pub fn required_key(
    channel: Option<Channel>,
    embedded: Option<&str>,
    override_key: Option<&[u8]>,
) -> Result<Option<ReleaseKey>, String> {
    if let Some(raw) = override_key {
        if channel.is_some() {
            return Err(format!(
                "release builds trust only their built-in ML-DSA-65 release key: drop --mldsa65-public-key / {PUBLIC_KEY_PATH_ENV}"
            ));
        }
        return parse_public_key_pem(raw).map(Some);
    }
    if let Some(pem) = embedded {
        return parse_public_key_pem(pem.as_bytes()).map(Some);
    }
    match channel {
        Some(Channel::Stable) => Err(
            "stable updates need the ML-DSA-65 release key, and this build has none: refusing to update on Ed25519 alone"
                .into(),
        ),
        Some(Channel::Nightly) | None => Ok(None),
    }
}

#[cfg(test)]
#[path = "pq_tests.rs"]
pub(crate) mod tests;
