//! Hybrid release signatures (lane goat2_p10_update_hybrid, owner decision D-2026-12-03-K).
//!
//! A release signs the same `SHA256SUMS` bytes twice: `SHA256SUMS.sig` is Ed25519 (unchanged, so
//! hosts that only know Ed25519 keep updating) and [MLDSA65_SUMS_SIGNATURE_FILE] is ML-DSA-65
//! (FIPS 204, pure mode) with the context string [MLDSA65_CONTEXT]. [verify_sums] accepts a release
//! when both verify, or Ed25519 alone only while [required_reason] finds no reason to need both:
//! a Stable build or release, an ML-DSA-65 key this host trusts, or a prefix that has already
//! taken a hybrid-signed release ([is_pinned]).

use std::{fs, io, path::Path};

use ml_dsa::{EncodedSignature, EncodedVerifyingKey, MlDsa65, Signature, VerifyingKey};

use super::release_source::{Channel, channel_of};

/// The ML-DSA-65 signature over `SHA256SUMS`, published beside `SHA256SUMS.sig`.
pub const MLDSA65_SUMS_SIGNATURE_FILE: &str = "SHA256SUMS.mldsa65.sig";
/// The ML-DSA-65 release public key the server archive ships beside goat2-host.
pub const RELEASE_MLDSA65_PUBLIC_KEY_FILE: &str = "release-public-key-mldsa65.pem";
/// FIPS 204 context string: an ML-DSA-65 signature the release key makes for anything else does
/// not verify as a signature over `SHA256SUMS`.
pub const MLDSA65_CONTEXT: &[u8] = b"goat2-release-sha256sums-v1";
/// Marker in the install prefix: this prefix has installed a hybrid-verified release, so it never
/// accepts an Ed25519-only release again.
pub const HYBRID_PIN_FILE: &str = "release-signatures-hybrid";
/// A file holding the trusted ML-DSA-65 release public key.
pub const MLDSA65_PUBLIC_KEY_PATH_ENV: &str = "GOAT2_RELEASE_MLDSA65_PUBLIC_KEY_PATH";
/// The trusted ML-DSA-65 release public key itself (PEM or base64).
pub const MLDSA65_PUBLIC_KEY_ENV: &str = "GOAT2_RELEASE_MLDSA65_PUBLIC_KEY";

const MLDSA65_PUBLIC_KEY_LEN: usize = 1952;
const MLDSA65_SIGNATURE_LEN: usize = 3309;
/// DER SubjectPublicKeyInfo header for an ML-DSA-65 public key (RFC 9881, id-ml-dsa-65
/// 2.16.840.1.101.3.4.3.18, no parameters, 1952-byte key in a BIT STRING).
pub(crate) const MLDSA65_SPKI_PREFIX: [u8; 22] = [
    0x30, 0x82, 0x07, 0xb2, 0x30, 0x0b, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x03,
    0x12, 0x03, 0x82, 0x07, 0xa1, 0x00,
];

/// Why an update must carry both signatures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HybridReason {
    /// The running build is a Stable release.
    StableBuild,
    /// The release being installed is a Stable release.
    StableRelease,
    /// This host trusts an ML-DSA-65 release key (shipped beside goat2-host or configured).
    KeyTrusted,
    /// This prefix has already installed a hybrid-verified release.
    Pinned,
}

impl HybridReason {
    fn describe(self) -> &'static str {
        match self {
            Self::StableBuild => "a Stable build",
            Self::StableRelease => "a Stable release",
            Self::KeyTrusted => "this host's ML-DSA-65 release key",
            Self::Pinned => {
                "this install, which already took a hybrid-signed release (no downgrade to Ed25519 only)"
            }
        }
    }
}

/// What a verified `SHA256SUMS` was signed with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verified {
    /// Ed25519 alone (accepted only when nothing requires both).
    Ed25519Only,
    /// Ed25519 and ML-DSA-65.
    Hybrid,
}

/// The first reason this update must carry both signatures, or None when Ed25519 alone is
/// accepted (a Nightly or dev build with no ML-DSA-65 key and no pin installing a non-Stable
/// release: the D-2026-12-03-K rollout).
pub fn required_reason(
    running_version: &str,
    release_version: Option<&str>,
    mldsa65_key_trusted: bool,
    pinned: bool,
) -> Option<HybridReason> {
    if channel_of(running_version) == Some(Channel::Stable) {
        Some(HybridReason::StableBuild)
    } else if release_version.and_then(channel_of) == Some(Channel::Stable) {
        Some(HybridReason::StableRelease)
    } else if mldsa65_key_trusted {
        Some(HybridReason::KeyTrusted)
    } else if pinned {
        Some(HybridReason::Pinned)
    } else {
        None
    }
}

/// Verifies `SHA256SUMS` (exact bytes) against both halves. The Ed25519 signature must always
/// verify. With a trusted ML-DSA-65 key and its signature, that must verify too; a trusted key
/// alone already requires it. Without both, the release is refused when `required` names a reason.
pub fn verify_sums(
    sums: &[u8],
    ed25519_signature: &[u8],
    ed25519_key: &[u8],
    mldsa65_signature: Option<&[u8]>,
    mldsa65_key: Option<&[u8]>,
    required: Option<HybridReason>,
) -> Result<Verified, String> {
    super::verify_release_signature_bytes(sums, ed25519_signature, ed25519_key)?;
    let required = required.or(mldsa65_key.map(|_| HybridReason::KeyTrusted));
    match (mldsa65_key, mldsa65_signature, required) {
        (Some(key), Some(signature), _) => {
            verify_mldsa65(sums, signature, key)?;
            Ok(Verified::Hybrid)
        }
        (_, _, None) => Ok(Verified::Ed25519Only),
        (Some(_), None, Some(reason)) => Err(format!(
            "release is signed with Ed25519 only; {} requires its ML-DSA-65 signature ({MLDSA65_SUMS_SIGNATURE_FILE})",
            reason.describe()
        )),
        (None, _, Some(reason)) => Err(format!(
            "{} requires Ed25519 and ML-DSA-65 release signatures, and no trusted ML-DSA-65 release key is configured ({RELEASE_MLDSA65_PUBLIC_KEY_FILE} beside goat2-host, --mldsa65-public-key, {MLDSA65_PUBLIC_KEY_PATH_ENV} or {MLDSA65_PUBLIC_KEY_ENV})",
            reason.describe()
        )),
    }
}

/// The refusal for a release that cannot carry both signatures (the direct `<archive>.sig` form
/// signs no `SHA256SUMS`), or that turned out to be Stable after Ed25519-only verification.
pub fn needs_hybrid_error(reason: HybridReason) -> String {
    format!(
        "{} requires a release whose SHA256SUMS carries Ed25519 and ML-DSA-65 signatures",
        reason.describe()
    )
}

/// Verifies an ML-DSA-65 signature over `payload` with the [MLDSA65_CONTEXT] context.
pub fn verify_mldsa65(
    payload: &[u8],
    signature_raw: &[u8],
    public_key_raw: &[u8],
) -> Result<(), String> {
    let key = decode_mldsa65_public_key(public_key_raw)?;
    let signature = decode_mldsa65_signature(signature_raw)?;
    if key.verify_with_context(payload, MLDSA65_CONTEXT, &signature) {
        Ok(())
    } else {
        Err("release ML-DSA-65 signature verification failed".into())
    }
}

fn mldsa65_key_from_bytes(bytes: &[u8]) -> Option<VerifyingKey<MlDsa65>> {
    let raw = match bytes.len() {
        MLDSA65_PUBLIC_KEY_LEN => bytes,
        n if n == MLDSA65_SPKI_PREFIX.len() + MLDSA65_PUBLIC_KEY_LEN
            && bytes.starts_with(&MLDSA65_SPKI_PREFIX) =>
        {
            &bytes[MLDSA65_SPKI_PREFIX.len()..]
        }
        _ => return None,
    };
    let encoded = EncodedVerifyingKey::<MlDsa65>::try_from(raw).ok()?;
    Some(VerifyingKey::decode(&encoded))
}

/// Decodes an ML-DSA-65 public key from SPKI PEM (`-----BEGIN PUBLIC KEY-----`), SPKI DER, the
/// raw 1952-byte key, or base64 of either.
pub fn decode_mldsa65_public_key(raw: &[u8]) -> Result<VerifyingKey<MlDsa65>, String> {
    if let Some(key) = mldsa65_key_from_bytes(raw) {
        return Ok(key);
    }
    if let Ok(text) = std::str::from_utf8(raw) {
        let trimmed = text.trim();
        let body = match trimmed.strip_prefix("-----BEGIN PUBLIC KEY-----") {
            Some(rest) => rest
                .strip_suffix("-----END PUBLIC KEY-----")
                .ok_or("invalid ML-DSA-65 release public key")?,
            None => trimmed,
        };
        if let Some(bytes) = super::decode_base64_standard(body)
            && let Some(key) = mldsa65_key_from_bytes(&bytes)
        {
            return Ok(key);
        }
    }
    Err("invalid ML-DSA-65 release public key".into())
}

/// Decodes an ML-DSA-65 signature from the raw 3309 bytes or base64.
pub fn decode_mldsa65_signature(raw: &[u8]) -> Result<Signature<MlDsa65>, String> {
    let decoded;
    let bytes = if raw.len() == MLDSA65_SIGNATURE_LEN {
        raw
    } else {
        decoded = std::str::from_utf8(raw)
            .ok()
            .and_then(super::decode_base64_standard)
            .ok_or("invalid ML-DSA-65 release signature")?;
        decoded.as_slice()
    };
    let encoded = EncodedSignature::<MlDsa65>::try_from(bytes)
        .map_err(|_| "invalid ML-DSA-65 release signature")?;
    Signature::decode(&encoded).ok_or_else(|| "invalid ML-DSA-65 release signature".into())
}

/// The trusted ML-DSA-65 release key, in the Ed25519 key's order: `--mldsa65-public-key`,
/// [MLDSA65_PUBLIC_KEY_PATH_ENV], [MLDSA65_PUBLIC_KEY_ENV], then [RELEASE_MLDSA65_PUBLIC_KEY_FILE]
/// beside goat2-host. None when there is none anywhere (a build from before the signer ships it).
pub fn resolve_mldsa65_public_key_from(
    explicit: Option<&Path>,
    env: impl Fn(&str) -> Option<String>,
    exe_dir: Option<&Path>,
) -> Result<Option<Vec<u8>>, String> {
    let label = "trusted ML-DSA-65 release public key file";
    if let Some(path) = explicit {
        return super::read_regular_bounded(path, super::MAX_PUBLIC_KEY_BYTES, label).map(Some);
    }
    if let Some(path) = env(MLDSA65_PUBLIC_KEY_PATH_ENV).filter(|p| !p.trim().is_empty()) {
        return super::read_regular_bounded(Path::new(&path), super::MAX_PUBLIC_KEY_BYTES, label)
            .map(Some);
    }
    if let Some(inline) = env(MLDSA65_PUBLIC_KEY_ENV).filter(|k| !k.trim().is_empty()) {
        if inline.len() as u64 > super::MAX_PUBLIC_KEY_BYTES {
            return Err("trusted ML-DSA-65 release public key is too large".into());
        }
        return Ok(Some(inline.into_bytes()));
    }
    if let Some(dir) = exe_dir {
        let shipped = dir.join(RELEASE_MLDSA65_PUBLIC_KEY_FILE);
        match fs::symlink_metadata(&shipped) {
            Ok(_) => {
                return super::read_regular_bounded(
                    &shipped,
                    super::MAX_PUBLIC_KEY_BYTES,
                    "ML-DSA-65 release public key beside goat2-host",
                )
                .map(Some);
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(_) => {
                return Err("ML-DSA-65 release public key beside goat2-host is unreadable".into());
            }
        }
    }
    Ok(None)
}

/// Whether this prefix has installed a hybrid-verified release. Anything at the pin path, or a
/// path that cannot be checked, counts as pinned (fail closed).
pub fn is_pinned(prefix: &Path) -> bool {
    match fs::symlink_metadata(prefix.join(HYBRID_PIN_FILE)) {
        Ok(_) => true,
        Err(e) => e.kind() != io::ErrorKind::NotFound,
    }
}

/// Records that this prefix took a hybrid-verified release; from now on it refuses Ed25519 only.
pub fn pin(prefix: &Path) -> Result<(), String> {
    if is_pinned(prefix) {
        return Ok(());
    }
    fs::create_dir_all(prefix).map_err(|e| format!("could not record hybrid release pin: {e}"))?;
    let tmp = prefix.join(format!(
        ".{HYBRID_PIN_FILE}.{}",
        uuid::Uuid::new_v4().simple()
    ));
    let result = fs::write(&tmp, "Ed25519+ML-DSA-65\n")
        .and_then(|()| fs::rename(&tmp, prefix.join(HYBRID_PIN_FILE)));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result.map_err(|e| format!("could not record hybrid release pin: {e}"))
}

/// The per-prefix update lock file.
pub const UPDATE_LOCK_FILE: &str = ".update.lock";

/// Held for one whole update of a prefix: verification, pin, publication and activation. A second
/// update of the same prefix, in this process or another, is refused while it is held, so a
/// release verified with Ed25519 alone cannot publish or activate after a concurrent hybrid update
/// pinned the prefix. Released on drop.
#[derive(Debug)]
pub struct PrefixLock {
    file: fs::File,
}

impl Drop for PrefixLock {
    fn drop(&mut self) {
        // A fork can keep the open file description alive past this close. Release the
        // lock as soon as the update finishes, even while that child is waiting to exec.
        let _ = self.file.unlock();
    }
}

/// Takes the update lock of `prefix` without waiting: an update that is already running keeps it.
pub fn lock_prefix(prefix: &Path) -> Result<PrefixLock, String> {
    fs::create_dir_all(prefix)
        .map_err(|e| format!("could not create {}: {e}", prefix.display()))?;
    let path = prefix.join(UPDATE_LOCK_FILE);
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&path)
        .map_err(|e| format!("could not open {}: {e}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(PrefixLock { file }),
        Err(fs::TryLockError::WouldBlock) => Err(format!(
            "another goat2-host update is running for {}; try again when it finishes",
            prefix.display()
        )),
        Err(fs::TryLockError::Error(e)) => Err(format!("could not lock {}: {e}", path.display())),
    }
}

#[cfg(test)]
#[path = "release_signature_tests.rs"]
pub(crate) mod tests;
