//! Post-quantum half of release verification (lane R4-PQ-1): FIPS 204 ML-DSA-65 over the exact
//! `SHA256SUMS` bytes, published as `SHA256SUMS.mldsa65.sig` beside the unchanged Ed25519
//! `SHA256SUMS.sig`. Hosts released before this slice never ask for the new file, so they keep
//! updating on Ed25519 alone. Ed25519 always has to pass; what ML-DSA-65 adds depends on the
//! [Policy] (lane R4-UPDATE-MLDSA):
//!
//! | policy | key + signature present | key present, signature absent | no key |
//! |---|---|---|---|
//! | [Policy::Prefer] (phase 1) | ML-DSA-65 must also pass | Ed25519 alone | Ed25519 alone |
//! | [Policy::Require] (phase 2) | ML-DSA-65 must also pass | refused | refused before any download |
//!
//! Stable builds always [Policy::Require] and refuse a request to lower it; nightly and local builds
//! default to [Policy::Prefer] and opt in to [Policy::Require] with [POLICY_ENV] or
//! `--mldsa65-policy require` ([policy_for]). A signature that is present but malformed, made for
//! other bytes or by another key is refused under both policies ([check]).
//!
//! Trust anchor: [EMBEDDED_RELEASE_MLDSA65_PUBLIC_KEY_PEM] is compiled into the binary, so it can
//! be neither deleted beside the binary nor replaced from the environment. A key given on the command
//! line or through `GOAT2_RELEASE_MLDSA65_PUBLIC_KEY_PATH` is honoured only by local builds (no
//! release channel); shipped builds refuse it ([resolve_trust]).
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
/// `--mldsa65-policy` / this variable: `prefer` or `require` ([Policy]).
pub const POLICY_ENV: &str = "GOAT2_RELEASE_MLDSA65_POLICY";

/// The release ML-DSA-65 public key every build of this commit trusts. None until the owner commits
/// the release key (`release-mldsa65-public-key.pem` here, read with `include_str!`); the release
/// workflow signs with ML-DSA-65 exactly when this file is committed
/// (`scripts/release/release-types.ts` `RELEASE_MLDSA65_PUBLIC_KEY_REPO_PATH`).
pub const EMBEDDED_RELEASE_MLDSA65_PUBLIC_KEY_PEM: Option<&str> =
    Some(include_str!("release-mldsa65-public-key.pem"));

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

/// Verifies an ML-DSA-65 signature file over `payload` using FIPS 204 domain `context`.
pub fn verify_with_context(
    payload: &[u8],
    context: &[u8],
    signature_file: &[u8],
    key: &ReleaseKey,
) -> Result<(), String> {
    if context.len() > 255 {
        return Err("invalid ML-DSA-65 context length".into());
    }
    let bytes = decode_signature_file(signature_file)?;
    let encoded = EncodedSignature::<MlDsa65>::try_from(bytes.as_slice())
        .map_err(|_| "invalid ML-DSA-65 release signature".to_owned())?;
    let signature =
        Signature::<MlDsa65>::decode(&encoded).ok_or("invalid ML-DSA-65 release signature")?;
    if key.0.verify_with_context(payload, context, &signature) {
        Ok(())
    } else {
        Err("release ML-DSA-65 signature verification failed".into())
    }
}

/// Verifies an ML-DSA-65 signature file over the exact `SHA256SUMS` bytes with the release context.
pub fn verify_sums(sums: &[u8], signature_file: &[u8], key: &ReleaseKey) -> Result<(), String> {
    verify_with_context(sums, SHA256SUMS_CONTEXT, signature_file, key)
}

/// How much an update relies on ML-DSA-65 next to Ed25519 (see the module table).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Policy {
    /// Phase 1: verify ML-DSA-65 whenever the key and the signature are both there.
    Prefer,
    /// Phase 2: both signatures must be there and valid.
    Require,
}

impl Policy {
    /// Parses `prefer` or `require`; anything else is an error, never a default.
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim() {
            "prefer" => Ok(Self::Prefer),
            "require" => Ok(Self::Require),
            _ => Err(format!(
                "--mldsa65-policy / {POLICY_ENV} must be prefer or require"
            )),
        }
    }

    /// The value [Policy::parse] reads back (`--mldsa65-policy <this>`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Prefer => "prefer",
            Self::Require => "require",
        }
    }
}

/// The policy [POLICY_ENV] asks for: None when unset or blank, an error for any other value.
pub fn policy_from_env() -> Result<Option<Policy>, String> {
    policy_from_value(std::env::var_os(POLICY_ENV).as_deref())
}

/// [policy_from_env] for one value of [POLICY_ENV] (None = unset). A value that is not exactly
/// prefer or require, including one that is not Unicode, is an error: the caller refuses to update
/// rather than fall back to the build's default.
fn policy_from_value(raw: Option<&std::ffi::OsStr>) -> Result<Option<Policy>, String> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let raw = raw
        .to_str()
        .ok_or_else(|| format!("{POLICY_ENV} must be prefer or require"))?;
    if raw.trim().is_empty() {
        return Ok(None);
    }
    Policy::parse(raw).map(Some)
}

/// The policy a build of `channel` applies, given an explicit request (`--mldsa65-policy` or
/// [POLICY_ENV]). Stable always requires and refuses a request to prefer; nightly and local builds
/// prefer unless asked to require.
pub fn policy_for(channel: Option<Channel>, requested: Option<Policy>) -> Result<Policy, String> {
    match (channel, requested) {
        (Some(Channel::Stable), Some(Policy::Prefer)) => Err(format!(
            "stable builds always require the ML-DSA-65 release signature: drop --mldsa65-policy prefer / {POLICY_ENV}=prefer"
        )),
        (Some(Channel::Stable), _) => Ok(Policy::Require),
        (_, Some(policy)) => Ok(policy),
        (_, None) => Ok(Policy::Prefer),
    }
}

/// What a host trusts for ML-DSA-65, settled before anything is fetched ([resolve_trust]).
#[derive(Debug)]
pub struct Trust {
    /// The ML-DSA-65 key signatures are checked with; None means this build has none.
    pub key: Option<ReleaseKey>,
    /// Always [Policy::Prefer] when `key` is None ([resolve_trust] refuses require without a key).
    pub policy: Policy,
}

impl Trust {
    /// Whether an update should look for `SHA256SUMS.mldsa65.sig` at all.
    pub fn wants_signature(&self) -> bool {
        self.key.is_some()
    }
}

/// Settles ML-DSA-65 trust for a build of `channel` (`release_source::channel_of` of the running
/// build) with built-in key `embedded`. `override_key` is the bytes of a key given by
/// `--mldsa65-public-key` or [PUBLIC_KEY_PATH_ENV] (local builds only); `requested` is an explicit
/// policy ([policy_for]). Require without any key is refused here, before a download.
pub fn resolve_trust(
    channel: Option<Channel>,
    embedded: Option<&str>,
    override_key: Option<&[u8]>,
    requested: Option<Policy>,
) -> Result<Trust, String> {
    let policy = policy_for(channel, requested)?;
    let key = trusted_key(channel, embedded, override_key)?;
    if key.is_none() && policy == Policy::Require {
        return Err(match channel {
            Some(Channel::Stable) => "stable updates need the ML-DSA-65 release key, and this build has none: refusing to update on Ed25519 alone".into(),
            _ => format!("--mldsa65-policy / {POLICY_ENV} require needs an ML-DSA-65 release key, and this build has none: refusing to update on Ed25519 alone"),
        });
    }
    Ok(Trust { key, policy })
}

/// The ML-DSA-65 key this build checks signatures with, or None.
fn trusted_key(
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
    Ok(None)
}

/// What the ML-DSA-65 half of a verified update rested on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The ML-DSA-65 signature verified over the same SHA256SUMS bytes as Ed25519.
    Verified,
    /// Accepted on Ed25519 alone (prefer: no key, or no signature published).
    Ed25519Only,
}

/// Enforces [Trust] over `payload` with FIPS 204 domain `context`. Fails closed if
/// `trust.policy == Policy::Require` and either the key or signature is absent.
pub fn check_with_context(
    trust: &Trust,
    payload: &[u8],
    context: &[u8],
    signature_file: Option<&[u8]>,
    missing_label: &str,
) -> Result<Outcome, String> {
    let Some(key) = &trust.key else {
        if trust.policy == Policy::Require {
            return Err(format!(
                "this host requires {missing_label}, and this build has no ML-DSA-65 release key"
            ));
        }
        return Ok(Outcome::Ed25519Only);
    };
    match (signature_file, trust.policy) {
        (Some(raw), _) => {
            verify_with_context(payload, context, raw, key).map(|()| Outcome::Verified)
        }
        (None, Policy::Prefer) => Ok(Outcome::Ed25519Only),
        (None, Policy::Require) => Err(format!(
            "this host requires the ML-DSA-65 release signature ({missing_label}) and the release has none"
        )),
    }
}

/// The ML-DSA-65 decision for one update, run after Ed25519 passed over the same in-memory
/// `sums`. `signature_file` is None only when the signature is truly absent (HTTP 404, or nothing at
/// the sibling path); a file that is there is always verified, whatever the policy.
pub fn check(trust: &Trust, sums: &[u8], signature_file: Option<&[u8]>) -> Result<Outcome, String> {
    check_with_context(
        trust,
        sums,
        SHA256SUMS_CONTEXT,
        signature_file,
        SIGNATURE_FILE,
    )
}

#[cfg(test)]
#[path = "pq_tests.rs"]
pub(crate) mod tests;
