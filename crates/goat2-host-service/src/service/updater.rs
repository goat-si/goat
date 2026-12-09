//! Headless `goat2-host` binary updater verification, atomic staging, and rollback contract.
//!
//! Enforces a strict fail-closed pipeline:
//! 1. Validate manifest metadata and verify the domain-separated Ed25519 signature against a
//!    pinned [`TrustedKeyring`] before touching the filesystem.
//! 2. Reject symlinks and non-regular files on both candidate and target paths.
//! 3. Stage the candidate binary into a private `create_new` file in the target's parent directory
//!    (same filesystem for atomic rename), sync to disk, and re-verify exact byte size and SHA-256
//!    on the staged file to eliminate source-to-stage TOCTOU races.
//! 4. Create a same-directory backup of the existing binary, arm [`UpdateRollbackGuard`], atomically
//!    swap into place, run the caller's health check, and automatically roll back on failure or
//!    uncommitted drop.

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
use ring::signature::{ED25519, UnparsedPublicKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Domain separation tag prepended to every signed update manifest payload.
pub const UPDATE_SIGNING_DOMAIN: &str = "goat2-host-update-v1";

/// Default upper bound on update payload size (512 MiB).
pub const DEFAULT_MAX_PAYLOAD_BYTES: u64 = 512 * 1024 * 1024;

/// Exact byte length of an Ed25519 public key.
pub const ED25519_PUBLIC_KEY_LEN: usize = 32;

/// Exact byte length of an Ed25519 signature.
pub const ED25519_SIGNATURE_LEN: usize = 64;

/// Errors returned by manifest verification, payload checks, atomic staging, and rollback.
#[derive(Debug, thiserror::Error)]
pub enum UpdaterError {
    #[error("invalid manifest field `{field}`: {reason}")]
    InvalidManifest {
        field: &'static str,
        reason: &'static str,
    },
    #[error("invalid keyring: {0}")]
    InvalidKeyring(&'static str),
    #[error("untrusted signing key id `{0}`")]
    UnknownKeyId(String),
    #[error("malformed Ed25519 signature")]
    MalformedSignature,
    #[error("Ed25519 signature verification failed")]
    InvalidSignature,
    #[error("target triple mismatch: expected `{expected}`, manifest has `{actual}`")]
    TargetTripleMismatch { expected: String, actual: String },
    #[error("update version `{candidate}` is not strictly newer than current version `{current}`")]
    DowngradeOrReplayRejected { current: String, candidate: String },
    #[error("unsafe path `{path}`: {reason}")]
    UnsafePath { path: PathBuf, reason: &'static str },
    #[error("payload size mismatch: expected {expected} bytes, got {actual} bytes")]
    SizeMismatch { expected: u64, actual: u64 },
    #[error("payload SHA-256 mismatch: expected {expected}, got {actual}")]
    Sha256Mismatch { expected: String, actual: String },
    #[error("filesystem error during {action}: {source}")]
    Io {
        action: &'static str,
        #[source]
        source: std::io::Error,
    },
    #[error("post-swap health check failed (rolled back cleanly): {reason}")]
    HealthCheckFailedRolledBack { reason: String },
    #[error(
        "post-swap health check failed ({health_check_reason}) and rollback failed: {rollback_error}"
    )]
    RollbackFailed {
        health_check_reason: String,
        rollback_error: String,
    },
    /// Signed manifests carry Ed25519 only (lane R4-UPDATE-MLDSA): refused where ML-DSA-65 is
    /// required ([signed_manifest_mldsa_gate]).
    #[error(
        "signed manifest updates carry no ML-DSA-65 signature and this host requires one (stable, or --mldsa65-policy / GOAT2_RELEASE_MLDSA65_POLICY require): update from a signed release with goat2-host update instead"
    )]
    MlDsaRequired,
    #[error("{0}")]
    MlDsaPolicy(String),
}

/// Signed release manifest describing a headless `goat2-host` binary update.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateManifest {
    pub version: String,
    pub target_triple: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub key_id: String,
    pub signature_ed25519: String,
}

impl UpdateManifest {
    /// Deterministic domain-separated byte sequence covered by `signature_ed25519`.
    pub fn canonical_signing_bytes(&self) -> Vec<u8> {
        format!(
            "{UPDATE_SIGNING_DOMAIN}\n{}\n{}\n{}\n{}\n",
            self.version, self.target_triple, self.size_bytes, self.sha256
        )
        .into_bytes()
    }

    /// Validate all manifest fields fail-closed and return the decoded 32-byte SHA-256 digest.
    pub fn validate(&self, max_payload_bytes: u64) -> Result<[u8; 32], UpdaterError> {
        validate_version(&self.version)?;
        validate_target_triple(&self.target_triple)?;
        if self.size_bytes == 0 || self.size_bytes > max_payload_bytes {
            return Err(UpdaterError::InvalidManifest {
                field: "size_bytes",
                reason: "must be > 0 and <= max_payload_bytes",
            });
        }
        let digest = parse_lowercase_sha256_hex(&self.sha256)?;
        validate_key_id(&self.key_id)?;
        let _ = decode_ed25519_signature(&self.signature_ed25519)?;
        Ok(digest)
    }
}

/// One pinned Ed25519 public signing key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustedSigningKey {
    pub key_id: String,
    pub public_key: [u8; ED25519_PUBLIC_KEY_LEN],
}

/// Pinned keyring of trusted Ed25519 release signing keys.
#[derive(Debug, Clone)]
pub struct TrustedKeyring {
    keys: HashMap<String, TrustedSigningKey>,
}

impl TrustedKeyring {
    /// Construct a validated keyring. Rejects empty keyrings, invalid or duplicate `key_id`s, and
    /// all-zero public keys.
    pub fn new(keys: impl IntoIterator<Item = TrustedSigningKey>) -> Result<Self, UpdaterError> {
        let mut map = HashMap::new();
        for key in keys {
            if validate_key_id(&key.key_id).is_err() {
                return Err(UpdaterError::InvalidKeyring("invalid signing key_id"));
            }
            if key.public_key == [0u8; ED25519_PUBLIC_KEY_LEN] {
                return Err(UpdaterError::InvalidKeyring(
                    "all-zero Ed25519 public key rejected",
                ));
            }
            if map.contains_key(&key.key_id) {
                return Err(UpdaterError::InvalidKeyring("duplicate signing key_id"));
            }
            map.insert(key.key_id.clone(), key);
        }
        if map.is_empty() {
            return Err(UpdaterError::InvalidKeyring(
                "keyring must contain at least one trusted signing key",
            ));
        }
        Ok(Self { keys: map })
    }

    /// Look up a trusted signing key by its `key_id`.
    pub fn get(&self, key_id: &str) -> Option<&TrustedSigningKey> {
        self.keys.get(key_id)
    }

    /// Number of trusted signing keys in this keyring.
    pub fn len(&self) -> usize {
        self.keys.len()
    }

    /// Whether the keyring has no keys (always `false` for validated keyrings).
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }
}

/// Verify an [`UpdateManifest`]'s fields and Ed25519 signature against `keyring` using the default
/// maximum payload size limit.
pub fn verify_manifest_signature(
    manifest: &UpdateManifest,
    keyring: &TrustedKeyring,
) -> Result<(), UpdaterError> {
    verify_manifest_signature_with_limit(manifest, keyring, DEFAULT_MAX_PAYLOAD_BYTES)
}

/// Verify an [`UpdateManifest`]'s fields and Ed25519 signature against `keyring` with an explicit
/// maximum payload size bound.
pub fn verify_manifest_signature_with_limit(
    manifest: &UpdateManifest,
    keyring: &TrustedKeyring,
    max_payload_bytes: u64,
) -> Result<(), UpdaterError> {
    manifest.validate(max_payload_bytes)?;
    let trusted = keyring
        .get(&manifest.key_id)
        .ok_or_else(|| UpdaterError::UnknownKeyId(manifest.key_id.clone()))?;
    let sig_bytes = decode_ed25519_signature(&manifest.signature_ed25519)?;
    let payload = manifest.canonical_signing_bytes();
    let verifier = UnparsedPublicKey::new(&ED25519, &trusted.public_key);
    verifier
        .verify(&payload, &sig_bytes)
        .map_err(|_| UpdaterError::InvalidSignature)
}

/// Verify that `path` is a regular file (never a symlink), matches `expected_size` exactly, and
/// has a SHA-256 digest matching `expected_hex` in constant time.
pub fn verify_file_sha256(
    path: &Path,
    expected_hex: &str,
    expected_size: u64,
) -> Result<[u8; 32], UpdaterError> {
    let expected_digest = parse_lowercase_sha256_hex(expected_hex)?;
    if expected_size == 0 {
        return Err(UpdaterError::InvalidManifest {
            field: "size_bytes",
            reason: "expected_size must be > 0",
        });
    }

    let meta = fs::symlink_metadata(path).map_err(|source| UpdaterError::Io {
        action: "stat payload",
        source,
    })?;
    if meta.file_type().is_symlink() {
        return Err(UpdaterError::UnsafePath {
            path: path.to_path_buf(),
            reason: "symlink payload rejected",
        });
    }
    if !meta.file_type().is_file() {
        return Err(UpdaterError::UnsafePath {
            path: path.to_path_buf(),
            reason: "non-regular payload file rejected",
        });
    }

    let mut file = open_regular_readonly_nofollow(path)?;
    let opened_meta = file.metadata().map_err(|source| UpdaterError::Io {
        action: "fstat payload",
        source,
    })?;
    if !opened_meta.file_type().is_file() {
        return Err(UpdaterError::UnsafePath {
            path: path.to_path_buf(),
            reason: "opened payload descriptor is not a regular file",
        });
    }

    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total_bytes: u64 = 0;

    loop {
        let n = file.read(&mut buf).map_err(|source| UpdaterError::Io {
            action: "read payload",
            source,
        })?;
        if n == 0 {
            break;
        }
        total_bytes = total_bytes.saturating_add(n as u64);
        if total_bytes > expected_size {
            return Err(UpdaterError::SizeMismatch {
                expected: expected_size,
                actual: total_bytes,
            });
        }
        hasher.update(&buf[..n]);
    }

    if total_bytes != expected_size {
        return Err(UpdaterError::SizeMismatch {
            expected: expected_size,
            actual: total_bytes,
        });
    }

    let actual_digest: [u8; 32] = hasher.finalize().into();
    if !crate::http_guard::constant_time_eq(&actual_digest, &expected_digest) {
        return Err(UpdaterError::Sha256Mismatch {
            expected: expected_hex.to_owned(),
            actual: encode_lowercase_hex(&actual_digest),
        });
    }
    Ok(actual_digest)
}

/// Platform-independent rename-aside replacement used on Windows so a currently running `.exe`
/// can be replaced atomically without failing with `ERROR_ACCESS_DENIED` / `SharingViolation`:
///
/// 1. Validate `old_path` lives in the same directory as `to` and is not a symlink; attempt to
///    remove any stale regular file at `old_path`. If `old_path` is locked (for example, during
///    rollback when the original running `.exe` still holds `<target>.old` open), fall back to a
///    unique sibling `<filename>.old.<pid>-<nonce>` path instead of aborting!
/// 2. If `to` exists (and is a regular non-symlink file), move `to` aside to the chosen aside path.
/// 3. Move staged `from` into `to`.
/// 4. If step 3 fails, immediately restore the aside path back to `to` before returning the error.
/// 5. On success, attempt best-effort removal of the aside path; if locked, leave it for
///    [`cleanup_stale_old_binary`] on next boot.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn replace_active_executable_via_rename_aside(
    from: &Path,
    to: &Path,
    old_path: &Path,
) -> std::io::Result<()> {
    replace_active_executable_via_rename_aside_with_remover(from, to, old_path, |p| {
        fs::remove_file(p)
    })
}

fn replace_active_executable_via_rename_aside_with_remover<R>(
    from: &Path,
    to: &Path,
    old_path: &Path,
    remove_fn: R,
) -> std::io::Result<()>
where
    R: FnMut(&Path) -> std::io::Result<()>,
{
    // A scanner that holds the staged or the running file for a moment refuses the rename with
    // os error 5/32/33 on Windows; each rename is retried briefly (crate::lock_retry, #4763).
    replace_active_executable_via_rename_aside_with_ops(from, to, old_path, remove_fn, |a, b| {
        crate::lock_retry::retry_io(|| fs::rename(a, b))
    })
}

fn replace_active_executable_via_rename_aside_with_ops<R, M>(
    from: &Path,
    to: &Path,
    old_path: &Path,
    mut remove_fn: R,
    mut rename_fn: M,
) -> std::io::Result<()>
where
    R: FnMut(&Path) -> std::io::Result<()>,
    M: FnMut(&Path, &Path) -> std::io::Result<()>,
{
    if old_path.parent().is_none() || old_path.parent() != to.parent() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "rename-aside .old path must share parent directory with target",
        ));
    }

    let aside_path = match fs::symlink_metadata(old_path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.file_type().is_file() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "refusing to overwrite symlink or non-regular .old path",
                ));
            }
            match remove_fn(old_path) {
                Ok(()) => old_path.to_path_buf(),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => old_path.to_path_buf(),
                Err(err) if is_locked_file_error(&err) => unique_fallback_old_path(to)?,
                Err(err) => return Err(err),
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => old_path.to_path_buf(),
        Err(err) => return Err(err),
    };

    let moved_aside = match fs::symlink_metadata(to) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.file_type().is_file() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "refusing to rename aside symlink or non-regular target",
                ));
            }
            rename_fn(to, &aside_path)?;
            true
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
        Err(err) => return Err(err),
    };

    match rename_fn(from, to) {
        Ok(()) => {
            if moved_aside {
                // Best-effort cleanup; on Windows a running `.exe` remains locked until exit and
                // is removed on next boot by `cleanup_stale_old_binary`.
                let _ = remove_fn(&aside_path);
            }
            Ok(())
        }
        Err(swap_err) => {
            if moved_aside && let Err(restore_err) = rename_fn(&aside_path, to) {
                return Err(std::io::Error::new(
                    swap_err.kind(),
                    format!(
                        "{swap_err}; restoring the previous binary from {} also failed: {restore_err}",
                        aside_path.display()
                    ),
                ));
            }
            Err(swap_err)
        }
    }
}

mod atomic;
pub use atomic::AtomicBinaryUpdater;
pub use atomic::UpdateReceipt;
pub use atomic::UpdateRollbackGuard;
mod version;
pub use version::ensure_strict_upgrade;
use version::*;
mod files;
pub use files::ALLOW_UNTRUSTED_UPDATE_KEYS_ENV;
pub use files::TRUSTED_KEYRING_FILE_NAME;
pub use files::cleanup_stale_old_binary;
pub use files::default_trusted_keyring_path;
pub use files::stale_old_binary_path;
use files::*;
mod cli;
pub use cli::SignedUpdateCliOptions;
pub use cli::current_target_triple;
pub use cli::decode_ed25519_public_key;
pub use cli::has_archive_update_args;
pub use cli::has_signed_update_args;
pub use cli::load_keyring_from_file;
pub use cli::load_manifest_from_file;
pub use cli::parse_signed_update_args;
pub use cli::parse_signed_update_args_with_policy;
pub use cli::run_signed_cli_update;
pub use cli::run_signed_cli_update_with_health_check;
pub use cli::signed_manifest_mldsa_gate;
use cli::*;

#[cfg(test)]
#[cfg(all(test, windows))]
#[path = "updater_windows_tests.rs"]
mod windows_tests;

#[cfg(test)]
mod tests;
