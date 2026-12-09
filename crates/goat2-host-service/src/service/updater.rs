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

/// Receipt returned after a verified binary update has been atomically applied and passed its
/// post-swap health check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateReceipt {
    pub version: String,
    pub sha256: String,
    pub size_bytes: u64,
    pub key_id: String,
}

/// RAII rollback guard protecting an atomic binary replacement.
///
/// Unless [`UpdateRollbackGuard::commit`] is called, dropping the guard automatically restores
/// `backup_path` onto `target_path` (or removes `target_path` if no prior binary existed) and
/// removes any leftover staged file.
#[derive(Debug)]
pub struct UpdateRollbackGuard {
    target_path: PathBuf,
    backup_path: Option<PathBuf>,
    staged_path: Option<PathBuf>,
    committed: bool,
    remove_backup_on_commit: bool,
}

impl UpdateRollbackGuard {
    /// Construct a new rollback guard for `target_path`.
    pub fn new(
        target_path: PathBuf,
        backup_path: Option<PathBuf>,
        staged_path: Option<PathBuf>,
        remove_backup_on_commit: bool,
    ) -> Self {
        Self {
            target_path,
            backup_path,
            staged_path,
            committed: false,
            remove_backup_on_commit,
        }
    }

    /// Path of the backup binary, if a prior target existed.
    pub fn backup_path(&self) -> Option<&Path> {
        self.backup_path.as_deref()
    }

    /// Disarm the guard after the post-swap health check passes and clean up temporary files.
    pub fn commit(mut self) -> Result<(), UpdaterError> {
        self.committed = true;
        if let Some(staged) = self.staged_path.take() {
            remove_if_exists(&staged, "remove staged binary")?;
        }
        if self.remove_backup_on_commit
            && let Some(backup) = self.backup_path.take()
        {
            remove_if_exists(&backup, "remove rollback backup")?;
        }
        Ok(())
    }

    /// Explicitly roll back the swap and surface any filesystem failure instead of swallowing it.
    pub fn rollback(mut self) -> Result<(), UpdaterError> {
        self.committed = true;
        self.perform_rollback()
    }

    /// Clean up staging/backup files when the swap failed before modifying `target_path`.
    ///
    /// Never deletes the backup if `target_path` was expected to exist and is now missing.
    fn abort_before_swap(mut self, target_existed: bool) {
        self.committed = true;
        if let Some(staged) = self.staged_path.take() {
            let _ = fs::remove_file(staged);
        }
        if target_existed && !self.target_path.exists() {
            // Preserve backup and attempt restoration rather than deleting the only copy.
            if let Err(err) = self.perform_rollback() {
                tracing::warn!(%err, target = %self.target_path.display(), "rollback after failed swap failed; backup preserved if present");
            }
            return;
        }
        if let Some(backup) = self.backup_path.take() {
            let _ = fs::remove_file(backup);
        }
    }

    fn clear_staged(&mut self) {
        self.staged_path = None;
    }

    fn perform_rollback(&mut self) -> Result<(), UpdaterError> {
        if let Some(staged) = self.staged_path.take() {
            let _ = fs::remove_file(&staged);
        }
        if let Some(backup) = self.backup_path.take() {
            replace_file_atomically(&backup, &self.target_path).map_err(|source| {
                UpdaterError::Io {
                    action: "restore rollback backup",
                    source,
                }
            })?;
            sync_parent_dir(&self.target_path);
        } else {
            remove_if_exists(&self.target_path, "remove unverified target")?;
            sync_parent_dir(&self.target_path);
        }
        Ok(())
    }
}

impl Drop for UpdateRollbackGuard {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        if let Err(err) = self.perform_rollback() {
            tracing::warn!(%err, target = %self.target_path.display(), "automatic update rollback failed on drop");
        }
    }
}

/// Fail-closed atomic binary updater with signature verification, TOCTOU-safe staging, and
/// automatic rollback.
#[derive(Debug, Clone, Copy)]
pub struct AtomicBinaryUpdater {
    max_payload_bytes: u64,
    remove_backup_on_commit: bool,
}

impl Default for AtomicBinaryUpdater {
    fn default() -> Self {
        Self {
            max_payload_bytes: DEFAULT_MAX_PAYLOAD_BYTES,
            remove_backup_on_commit: true,
        }
    }
}

impl AtomicBinaryUpdater {
    /// Create an updater with default settings (`512 MiB` max payload, remove backup on commit).
    pub fn new() -> Self {
        Self::default()
    }

    /// Override the maximum accepted payload size in bytes.
    pub fn with_max_payload_bytes(mut self, max_payload_bytes: u64) -> Self {
        self.max_payload_bytes = max_payload_bytes;
        self
    }

    /// Configure whether the temporary rollback backup is deleted after commit (default `true`).
    pub fn with_remove_backup_on_commit(mut self, remove: bool) -> Self {
        self.remove_backup_on_commit = remove;
        self
    }

    /// Verify `manifest` against `keyring`, `current_version` (strict SemVer upgrade, blocking
    /// downgrades and replays), and `expected_target_triple` (blocking cross-platform binaries),
    /// stage `candidate_path` beside `target_path`, re-verify exact size and SHA-256 on the staged
    /// file, atomically swap into place with an armed [`UpdateRollbackGuard`], and run
    /// `health_check(target_path)`.
    #[allow(clippy::too_many_arguments)]
    pub fn stage_and_apply<F>(
        &self,
        target_path: &Path,
        candidate_path: &Path,
        manifest: &UpdateManifest,
        keyring: &TrustedKeyring,
        current_version: &str,
        expected_target_triple: &str,
        health_check: F,
    ) -> Result<UpdateReceipt, UpdaterError>
    where
        F: FnOnce(&Path) -> Result<(), String>,
    {
        // 1. Validate manifest, verify Ed25519 signature, check target_triple match, and enforce
        // strict monotonic SemVer upgrade BEFORE touching disk.
        verify_manifest_signature_with_limit(manifest, keyring, self.max_payload_bytes)?;
        validate_target_triple(expected_target_triple)?;
        if manifest.target_triple != expected_target_triple {
            return Err(UpdaterError::TargetTripleMismatch {
                expected: expected_target_triple.to_owned(),
                actual: manifest.target_triple.clone(),
            });
        }
        ensure_strict_upgrade(current_version, &manifest.version)?;

        // 2. Validate target_path parent, target_path, and candidate_path (reject symlinks).
        let parent = target_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .ok_or_else(|| UpdaterError::UnsafePath {
                path: target_path.to_path_buf(),
                reason: "target_path must have a parent directory",
            })?;
        let target_name = target_path
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty() && !s.contains('/') && !s.contains('\\'))
            .ok_or_else(|| UpdaterError::UnsafePath {
                path: target_path.to_path_buf(),
                reason: "target_path must have a valid UTF-8 file name",
            })?;

        let parent_meta = fs::symlink_metadata(parent).map_err(|source| UpdaterError::Io {
            action: "stat target parent directory",
            source,
        })?;
        if parent_meta.file_type().is_symlink() || !parent_meta.file_type().is_dir() {
            return Err(UpdaterError::UnsafePath {
                path: parent.to_path_buf(),
                reason: "target parent must be a real directory (not a symlink)",
            });
        }

        let target_exists = match fs::symlink_metadata(target_path) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(UpdaterError::UnsafePath {
                        path: target_path.to_path_buf(),
                        reason: "symlink target rejected",
                    });
                }
                if !meta.file_type().is_file() {
                    return Err(UpdaterError::UnsafePath {
                        path: target_path.to_path_buf(),
                        reason: "non-regular target file rejected",
                    });
                }
                true
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
            Err(source) => {
                return Err(UpdaterError::Io {
                    action: "stat target binary",
                    source,
                });
            }
        };

        let cand_meta =
            fs::symlink_metadata(candidate_path).map_err(|source| UpdaterError::Io {
                action: "stat candidate binary",
                source,
            })?;
        if cand_meta.file_type().is_symlink() {
            return Err(UpdaterError::UnsafePath {
                path: candidate_path.to_path_buf(),
                reason: "symlink candidate rejected",
            });
        }
        if !cand_meta.file_type().is_file() {
            return Err(UpdaterError::UnsafePath {
                path: candidate_path.to_path_buf(),
                reason: "non-regular candidate file rejected",
            });
        }

        // 3. Stage candidate into a unique private file in target_path.parent().
        let nonce = uuid::Uuid::new_v4().simple().to_string();
        let staged_path = parent.join(format!(".{target_name}.stage.{nonce}"));
        let stage_res = stage_candidate_file(candidate_path, &staged_path, manifest.size_bytes);
        if let Err(err) = stage_res {
            let _ = fs::remove_file(&staged_path);
            return Err(err);
        }

        // 4. Re-verify exact size + SHA-256 on the staged file on disk (eliminates TOCTOU).
        if let Err(err) = verify_file_sha256(&staged_path, &manifest.sha256, manifest.size_bytes) {
            let _ = fs::remove_file(&staged_path);
            return Err(err);
        }

        // 5. Create same-directory backup of existing target binary (if any).
        let backup_path = if target_exists {
            let path = parent.join(format!(".{target_name}.rollback.{nonce}"));
            if let Err(err) = create_backup_file(target_path, &path) {
                let _ = fs::remove_file(&staged_path);
                let _ = fs::remove_file(&path);
                return Err(err);
            }
            Some(path)
        } else {
            None
        };

        // 6. Arm RAII rollback guard BEFORE atomic swap.
        let mut guard = UpdateRollbackGuard::new(
            target_path.to_path_buf(),
            backup_path,
            Some(staged_path.clone()),
            self.remove_backup_on_commit,
        );

        // Atomic swap into place.
        if let Err(source) = replace_file_atomically(&staged_path, target_path) {
            guard.abort_before_swap(target_exists);
            return Err(UpdaterError::Io {
                action: "atomic swap staged binary into target",
                source,
            });
        }
        guard.clear_staged();
        sync_parent_dir(target_path);

        // 7. Run caller's post-swap health check.
        match health_check(target_path) {
            Ok(()) => {
                // Swap and health check succeeded; backup cleanup failure must not report the live
                // update as failed.
                if let Err(err) = guard.commit() {
                    tracing::warn!(%err, target = %target_path.display(), "failed to clean up rollback backup after committed update");
                }
                Ok(UpdateReceipt {
                    version: manifest.version.clone(),
                    sha256: manifest.sha256.clone(),
                    size_bytes: manifest.size_bytes,
                    key_id: manifest.key_id.clone(),
                })
            }
            Err(reason) => match guard.rollback() {
                Ok(()) => Err(UpdaterError::HealthCheckFailedRolledBack { reason }),
                Err(rollback_err) => Err(UpdaterError::RollbackFailed {
                    health_check_reason: reason,
                    rollback_error: rollback_err.to_string(),
                }),
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PrereleaseIdent {
    Numeric(u64),
    AlphaNumeric(String),
}

impl Ord for PrereleaseIdent {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        match (self, other) {
            (Self::Numeric(a), Self::Numeric(b)) => a.cmp(b),
            (Self::Numeric(_), Self::AlphaNumeric(_)) => Ordering::Less,
            (Self::AlphaNumeric(_), Self::Numeric(_)) => Ordering::Greater,
            (Self::AlphaNumeric(a), Self::AlphaNumeric(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for PrereleaseIdent {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// Strict SemVer 2.0 release version (`MAJOR.MINOR.PATCH[-prerelease][+build]`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct SemVer {
    major: u64,
    minor: u64,
    patch: u64,
    prerelease: Vec<PrereleaseIdent>,
}

impl SemVer {
    fn parse(raw: &str) -> Result<Self, UpdaterError> {
        // Strip build metadata (+...) which does not affect precedence per SemVer 2.0.
        let without_build = match raw.split_once('+') {
            Some((head, build)) => {
                if build.is_empty()
                    || build.split('.').any(|seg| {
                        seg.is_empty()
                            || !seg.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    })
                {
                    return Err(UpdaterError::InvalidManifest {
                        field: "version",
                        reason: "invalid SemVer build metadata",
                    });
                }
                head
            }
            None => raw,
        };

        let (core, pre_opt) = match without_build.split_once('-') {
            Some((c, pre)) => (c, Some(pre)),
            None => (without_build, None),
        };

        let mut parts = core.split('.');
        let parse_num = |seg: Option<&str>| -> Result<u64, UpdaterError> {
            let s = seg.ok_or(UpdaterError::InvalidManifest {
                field: "version",
                reason: "expected MAJOR.MINOR.PATCH SemVer format",
            })?;
            if s.is_empty()
                || (s.len() > 1 && s.starts_with('0'))
                || !s.bytes().all(|b| b.is_ascii_digit())
            {
                return Err(UpdaterError::InvalidManifest {
                    field: "version",
                    reason: "invalid SemVer numeric component",
                });
            }
            s.parse::<u64>().map_err(|_| UpdaterError::InvalidManifest {
                field: "version",
                reason: "SemVer numeric component overflow",
            })
        };

        let major = parse_num(parts.next())?;
        let minor = parse_num(parts.next())?;
        let patch = parse_num(parts.next())?;
        if parts.next().is_some() {
            return Err(UpdaterError::InvalidManifest {
                field: "version",
                reason: "expected exactly three MAJOR.MINOR.PATCH components",
            });
        }

        let mut prerelease = Vec::new();
        if let Some(pre) = pre_opt {
            if pre.is_empty() {
                return Err(UpdaterError::InvalidManifest {
                    field: "version",
                    reason: "empty SemVer prerelease section",
                });
            }
            for seg in pre.split('.') {
                if seg.is_empty() || !seg.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
                    return Err(UpdaterError::InvalidManifest {
                        field: "version",
                        reason: "invalid SemVer prerelease identifier",
                    });
                }
                if seg.bytes().all(|b| b.is_ascii_digit()) {
                    if seg.len() > 1 && seg.starts_with('0') {
                        return Err(UpdaterError::InvalidManifest {
                            field: "version",
                            reason: "numeric SemVer prerelease identifier has leading zero",
                        });
                    }
                    let num = seg
                        .parse::<u64>()
                        .map_err(|_| UpdaterError::InvalidManifest {
                            field: "version",
                            reason: "SemVer prerelease numeric overflow",
                        })?;
                    prerelease.push(PrereleaseIdent::Numeric(num));
                } else {
                    prerelease.push(PrereleaseIdent::AlphaNumeric(seg.to_owned()));
                }
            }
        }

        Ok(Self {
            major,
            minor,
            patch,
            prerelease,
        })
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        match (self.major, self.minor, self.patch).cmp(&(other.major, other.minor, other.patch)) {
            Ordering::Equal => match (self.prerelease.is_empty(), other.prerelease.is_empty()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => self.prerelease.cmp(&other.prerelease),
            },
            ord => ord,
        }
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// Verify that `candidate_version` is strictly newer than `current_version` per SemVer 2.0.
pub fn ensure_strict_upgrade(
    current_version: &str,
    candidate_version: &str,
) -> Result<(), UpdaterError> {
    validate_version(current_version)?;
    validate_version(candidate_version)?;
    let current = SemVer::parse(current_version)?;
    let candidate = SemVer::parse(candidate_version)?;
    if candidate <= current {
        return Err(UpdaterError::DowngradeOrReplayRejected {
            current: current_version.to_owned(),
            candidate: candidate_version.to_owned(),
        });
    }
    Ok(())
}

fn validate_version(version: &str) -> Result<(), UpdaterError> {
    if version.is_empty()
        || version.len() > 128
        || version.contains("..")
        || version.contains('/')
        || version.contains('\\')
    {
        return Err(UpdaterError::InvalidManifest {
            field: "version",
            reason: "must be non-empty safe ASCII without path separators or `..`",
        });
    }
    let bytes = version.as_bytes();
    if !bytes[0].is_ascii_alphanumeric()
        || !bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+' | b'_'))
    {
        return Err(UpdaterError::InvalidManifest {
            field: "version",
            reason: "contains disallowed characters",
        });
    }
    Ok(())
}

fn validate_target_triple(triple: &str) -> Result<(), UpdaterError> {
    if triple.is_empty()
        || triple.len() > 128
        || triple.contains("..")
        || triple.contains('/')
        || triple.contains('\\')
    {
        return Err(UpdaterError::InvalidManifest {
            field: "target_triple",
            reason: "must be non-empty safe ASCII",
        });
    }
    if !triple
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(UpdaterError::InvalidManifest {
            field: "target_triple",
            reason: "contains disallowed characters",
        });
    }
    Ok(())
}

fn validate_key_id(key_id: &str) -> Result<(), UpdaterError> {
    if key_id.is_empty() || key_id.len() > 128 {
        return Err(UpdaterError::InvalidManifest {
            field: "key_id",
            reason: "must be 1..=128 safe ASCII characters",
        });
    }
    if !key_id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
    {
        return Err(UpdaterError::InvalidManifest {
            field: "key_id",
            reason: "contains disallowed characters",
        });
    }
    Ok(())
}

fn parse_lowercase_sha256_hex(hex: &str) -> Result<[u8; 32], UpdaterError> {
    if hex.len() != 64
        || !hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(UpdaterError::InvalidManifest {
            field: "sha256",
            reason: "must be 64 lowercase hexadecimal characters",
        });
    }
    decode_hex_fixed::<32>(hex).ok_or(UpdaterError::InvalidManifest {
        field: "sha256",
        reason: "invalid hex encoding",
    })
}

fn decode_ed25519_signature(encoded: &str) -> Result<[u8; ED25519_SIGNATURE_LEN], UpdaterError> {
    if encoded.is_empty() || encoded.len() > 256 || !encoded.is_ascii() {
        return Err(UpdaterError::MalformedSignature);
    }
    if encoded.len() == ED25519_SIGNATURE_LEN * 2
        && encoded.bytes().all(|b| b.is_ascii_hexdigit())
        && let Some(bytes) = decode_hex_fixed::<ED25519_SIGNATURE_LEN>(encoded)
    {
        return Ok(bytes);
    }
    for engine in [&STANDARD, &STANDARD_NO_PAD, &URL_SAFE, &URL_SAFE_NO_PAD] {
        if let Ok(decoded) = engine.decode(encoded)
            && decoded.len() == ED25519_SIGNATURE_LEN
        {
            let mut out = [0u8; ED25519_SIGNATURE_LEN];
            out.copy_from_slice(&decoded);
            return Ok(out);
        }
    }
    Err(UpdaterError::MalformedSignature)
}

fn decode_hex_fixed<const N: usize>(hex: &str) -> Option<[u8; N]> {
    if hex.len() != N * 2 {
        return None;
    }
    let bytes = hex.as_bytes();
    let mut out = [0u8; N];
    for i in 0..N {
        let hi = hex_nibble(bytes[i * 2])?;
        let lo = hex_nibble(bytes[i * 2 + 1])?;
        out[i] = (hi << 4) | lo;
    }
    Some(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn encode_lowercase_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn open_regular_readonly_nofollow(path: &Path) -> Result<File, UpdaterError> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    // Windows: open the link itself (FILE_FLAG_OPEN_REPARSE_POINT), never what a symlink or junction
    // points at, and refuse it below (issue #4762), as O_NOFOLLOW does on Unix.
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = opts.open(path).map_err(|source| UpdaterError::Io {
        action: "open regular file",
        source,
    })?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let meta = file.metadata().map_err(|source| UpdaterError::Io {
            action: "stat opened file",
            source,
        })?;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 || !meta.is_file() {
            return Err(UpdaterError::UnsafePath {
                path: path.to_path_buf(),
                reason: "a reparse point (symlink or junction) or non-file was rejected",
            });
        }
    }
    Ok(file)
}

/// FILE_FLAG_OPEN_REPARSE_POINT (winbase.h).
#[cfg(windows)]
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
/// FILE_ATTRIBUTE_REPARSE_POINT (winnt.h).
#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

fn create_private_new_file(path: &Path) -> Result<File, UpdaterError> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o700).custom_flags(libc::O_NOFOLLOW);
    }
    opts.open(path).map_err(|source| UpdaterError::Io {
        action: "create staged file",
        source,
    })
}

fn stage_candidate_file(
    candidate_path: &Path,
    staged_path: &Path,
    expected_size: u64,
) -> Result<(), UpdaterError> {
    let mut src = open_regular_readonly_nofollow(candidate_path)?;
    let src_meta = src.metadata().map_err(|source| UpdaterError::Io {
        action: "fstat candidate binary",
        source,
    })?;
    if !src_meta.file_type().is_file() {
        return Err(UpdaterError::UnsafePath {
            path: candidate_path.to_path_buf(),
            reason: "candidate descriptor is not a regular file",
        });
    }

    let mut dst = create_private_new_file(staged_path)?;
    let mut buf = [0u8; 64 * 1024];
    let mut copied: u64 = 0;
    loop {
        let n = src.read(&mut buf).map_err(|source| UpdaterError::Io {
            action: "read candidate binary",
            source,
        })?;
        if n == 0 {
            break;
        }
        copied = copied.saturating_add(n as u64);
        if copied > expected_size {
            return Err(UpdaterError::SizeMismatch {
                expected: expected_size,
                actual: copied,
            });
        }
        dst.write_all(&buf[..n])
            .map_err(|source| UpdaterError::Io {
                action: "write staged binary",
                source,
            })?;
    }

    if copied != expected_size {
        return Err(UpdaterError::SizeMismatch {
            expected: expected_size,
            actual: copied,
        });
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        dst.set_permissions(fs::Permissions::from_mode(0o755))
            .map_err(|source| UpdaterError::Io {
                action: "chmod staged binary",
                source,
            })?;
    }
    dst.sync_all().map_err(|source| UpdaterError::Io {
        action: "fsync staged binary",
        source,
    })?;
    Ok(())
}

fn create_backup_file(target_path: &Path, backup_path: &Path) -> Result<(), UpdaterError> {
    let meta = fs::symlink_metadata(target_path).map_err(|source| UpdaterError::Io {
        action: "stat target before backup",
        source,
    })?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err(UpdaterError::UnsafePath {
            path: target_path.to_path_buf(),
            reason: "target must be a regular file before backup",
        });
    }

    if fs::hard_link(target_path, backup_path).is_ok() {
        return Ok(());
    }

    let mut src = open_regular_readonly_nofollow(target_path)?;
    let perms = src
        .metadata()
        .map_err(|source| UpdaterError::Io {
            action: "read target permissions",
            source,
        })?
        .permissions();
    let mut dst = create_private_new_file(backup_path)?;
    std::io::copy(&mut src, &mut dst).map_err(|source| UpdaterError::Io {
        action: "copy target to rollback backup",
        source,
    })?;
    dst.set_permissions(perms)
        .map_err(|source| UpdaterError::Io {
            action: "restore permissions on rollback backup",
            source,
        })?;
    dst.sync_all().map_err(|source| UpdaterError::Io {
        action: "fsync rollback backup",
        source,
    })?;
    Ok(())
}

/// Maximum serialized JSON manifest or keyring file size (64 KiB).
const MAX_METADATA_FILE_BYTES: u64 = 64 * 1024;

/// Default filename of the owner-only trusted release signing keyring inside `<data_dir>`.
pub const TRUSTED_KEYRING_FILE_NAME: &str = "release-keyring.json";

/// Dev/test-only environment opt-in (`=1`) that allows overriding the pinned trusted keyring with
/// inline `--public-key` or an arbitrary `--keyring` path. Refused by default in production.
pub const ALLOW_UNTRUSTED_UPDATE_KEYS_ENV: &str = "GOAT2_ALLOW_UNTRUSTED_UPDATE_KEYS";

static FALLBACK_OLD_NONCE: AtomicU64 = AtomicU64::new(1);

fn is_locked_file_error(err: &std::io::Error) -> bool {
    err.kind() == std::io::ErrorKind::PermissionDenied || matches!(err.raw_os_error(), Some(5 | 32))
}

/// Derive the fixed default trusted release keyring path `<data_dir>/release-keyring.json`.
pub fn default_trusted_keyring_path(data_dir: &Path) -> PathBuf {
    data_dir.join(TRUSTED_KEYRING_FILE_NAME)
}

/// Derive the sibling `<target>.old` path used for Windows active-executable rename-aside swaps.
///
/// Validates that the derived path stays strictly inside `target_path.parent()` with a safe UTF-8
/// filename.
pub fn stale_old_binary_path(target_path: &Path) -> Result<PathBuf, UpdaterError> {
    let (parent, name) = split_target_parent_and_name(target_path)?;
    Ok(parent.join(format!("{name}.old")))
}

fn split_target_parent_and_name(target_path: &Path) -> Result<(&Path, &str), UpdaterError> {
    let parent = target_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| UpdaterError::UnsafePath {
            path: target_path.to_path_buf(),
            reason: "target_path must have a parent directory",
        })?;
    let name = target_path
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty() && !s.contains('/') && !s.contains('\\'))
        .ok_or_else(|| UpdaterError::UnsafePath {
            path: target_path.to_path_buf(),
            reason: "target_path must have a valid UTF-8 file name",
        })?;
    Ok((parent, name))
}

fn unique_fallback_old_path(to: &Path) -> std::io::Result<PathBuf> {
    let (parent, name) = split_target_parent_and_name(to)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidInput, err.to_string()))?;
    let pid = std::process::id();
    for _ in 0..64 {
        let nonce = FALLBACK_OLD_NONCE.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!("{name}.old.{pid}-{nonce}"));
        if candidate.parent() != Some(parent) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "fallback .old path escaped target parent directory",
            ));
        }
        match fs::symlink_metadata(&candidate) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(candidate),
            Ok(_) => continue,
            Err(err) => return Err(err),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "could not allocate unique sibling fallback .old path",
    ))
}

fn try_remove_stale_old_file(path: &Path) -> Result<bool, UpdaterError> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(source) => {
            return Err(UpdaterError::Io {
                action: "stat stale .old binary",
                source,
            });
        }
    };
    if meta.file_type().is_symlink() {
        return Err(UpdaterError::UnsafePath {
            path: path.to_path_buf(),
            reason: "refusing to remove symlink stale .old binary",
        });
    }
    if !meta.file_type().is_file() {
        return Err(UpdaterError::UnsafePath {
            path: path.to_path_buf(),
            reason: "stale .old path is not a regular file",
        });
    }
    match fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(err) if is_locked_file_error(&err) => {
            // Still locked by a running previous instance on Windows; retry on next boot.
            Ok(false)
        }
        Err(source) => Err(UpdaterError::Io {
            action: "remove stale .old binary",
            source,
        }),
    }
}

/// Best-effort cleanup of stale `<target>.old` and `<target>.old.*` binaries left behind by a
/// prior Windows self-update or rollback.
///
/// Returns `Ok(true)` if at least one stale regular file was removed, `Ok(false)` if no stale
/// files existed or all remaining ones are still locked by a running process, and
/// `Err(UpdaterError::UnsafePath)` if any matching `.old` / `.old.*` entry is a symlink or
/// non-regular file.
pub fn cleanup_stale_old_binary(target_path: &Path) -> Result<bool, UpdaterError> {
    let (parent, name) = split_target_parent_and_name(target_path)?;
    let old_path = parent.join(format!("{name}.old"));
    let mut removed_any = try_remove_stale_old_file(&old_path)?;

    let fallback_prefix = format!("{name}.old.");
    let entries = match fs::read_dir(parent) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(removed_any),
        Err(source) => {
            return Err(UpdaterError::Io {
                action: "scan parent directory for stale .old binaries",
                source,
            });
        }
    };
    let mut first_unsafe_err: Option<UpdaterError> = None;
    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(_) => continue,
        };
        let file_name = entry.file_name();
        let Some(file_name_str) = file_name.to_str() else {
            continue;
        };
        if !file_name_str.starts_with(&fallback_prefix) {
            continue;
        }
        match try_remove_stale_old_file(&entry.path()) {
            Ok(true) => removed_any = true,
            Ok(false) => {}
            Err(err @ UpdaterError::UnsafePath { .. }) => {
                // Skip unsafe symlink/non-regular sibling and continue sweeping safe regular files.
                if first_unsafe_err.is_none() {
                    first_unsafe_err = Some(err);
                }
            }
            Err(err) => return Err(err),
        }
    }

    if let Some(err) = first_unsafe_err {
        return Err(err);
    }

    Ok(removed_any)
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

fn replace_file_atomically(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        let old_path = stale_old_binary_path(to).map_err(|err| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, err.to_string())
        })?;
        replace_active_executable_via_rename_aside(from, to, &old_path)
    }
    #[cfg(not(windows))]
    {
        // POSIX `rename(2)` atomically replaces an existing regular destination even when the old
        // binary is currently executing (its open inode stays mapped until process exit).
        fs::rename(from, to)
    }
}

/// CLI options for applying an Ed25519-signed atomic host binary update via `goat2-host update`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedUpdateCliOptions {
    pub data_dir: PathBuf,
    pub manifest_path: PathBuf,
    pub candidate_path: PathBuf,
    pub target_path: PathBuf,
    pub keyring_path: Option<PathBuf>,
    pub inline_public_keys: Vec<(String, String)>,
    pub current_version: String,
    pub expected_target_triple: String,
    pub skip_health_check: bool,
    pub allow_untrusted_keys: bool,
    /// `--mldsa65-policy` or `GOAT2_RELEASE_MLDSA65_POLICY` (the flag wins); None = the build's
    /// default ([crate::update::pq::policy_for]).
    pub mldsa65_policy: Option<crate::update::pq::Policy>,
}

/// Compile-time host target triple used as the default `expected_target_triple` for signed updates.
pub fn current_target_triple() -> String {
    let arch = std::env::consts::ARCH;
    #[cfg(target_os = "macos")]
    let os_abi = "apple-darwin";
    #[cfg(all(target_os = "linux", target_env = "musl"))]
    let os_abi = "unknown-linux-musl";
    #[cfg(all(target_os = "linux", not(target_env = "musl")))]
    let os_abi = "unknown-linux-gnu";
    #[cfg(all(target_os = "windows", target_env = "gnu"))]
    let os_abi = "pc-windows-gnu";
    #[cfg(all(target_os = "windows", not(target_env = "gnu")))]
    let os_abi = "pc-windows-msvc";
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    let os_abi = std::env::consts::OS;
    format!("{arch}-{os_abi}")
}

/// Returns `true` when any `goat2-host update` CLI argument is exclusive to the archive-based
/// release staging pipeline (`crate::update::Options::parse`).
pub fn has_archive_update_args(args: &[String]) -> bool {
    args.iter().any(|arg| {
        matches!(
            arg.as_str(),
            "--archive"
                | "--base-url"
                | "--sha256"
                | "--signature"
                | "--version"
                | "--prefix"
                | "--yes"
                | "--stage-only"
                | "--allow-downgrade"
                | "--allow-channel-switch"
        )
    })
}

fn has_exclusive_signed_update_args(args: &[String]) -> bool {
    args.iter().any(|arg| {
        matches!(
            arg.as_str(),
            "--manifest"
                | "--candidate"
                | "--target"
                | "--keyring"
                | "--current-version"
                | "--target-triple"
                | "--skip-health-check"
        )
    })
}

/// Returns `true` when any `goat2-host update` CLI argument invokes the Ed25519-signed binary
/// updater pipeline rather than archive staging.
///
/// `--public-key` is shared between both pipelines: when combined with archive-update flags
/// (such as `--archive` or `--base-url`) without signed-only flags, it routes to archive staging;
/// when passed with signed-only flags or without archive flags, it routes to the signed updater
/// pipeline (which fails closed by default unless `GOAT2_ALLOW_UNTRUSTED_UPDATE_KEYS=1`).
pub fn has_signed_update_args(args: &[String]) -> bool {
    if has_exclusive_signed_update_args(args) {
        return true;
    }
    if has_archive_update_args(args) {
        return false;
    }
    args.iter().any(|arg| arg == "--public-key")
}

fn allow_untrusted_update_keys_from_env() -> bool {
    std::env::var(ALLOW_UNTRUSTED_UPDATE_KEYS_ENV).as_deref() == Ok("1")
}

/// Parse `goat2-host update` arguments for the Ed25519-signed atomic updater pipeline.
///
/// Fails closed if required flags (`--manifest`, `--candidate`, `--target`) are missing, if
/// incompatible/unknown flags are provided, or if production CLI attempts to supply inline
/// `--public-key` or an arbitrary `--keyring` path outside the owner-only pinned keyring at
/// `<data_dir>/release-keyring.json` (unless `GOAT2_ALLOW_UNTRUSTED_UPDATE_KEYS=1` is set for
/// dev/testing).
pub fn parse_signed_update_args(args: Vec<String>) -> Result<SignedUpdateCliOptions, String> {
    parse_signed_update_args_with_policy(args, allow_untrusted_update_keys_from_env())
}

/// Parse `goat2-host update` signed arguments with an explicit `allow_untrusted_keys` policy flag.
pub fn parse_signed_update_args_with_policy(
    args: Vec<String>,
    allow_untrusted_keys: bool,
) -> Result<SignedUpdateCliOptions, String> {
    let mut data_dir: Option<PathBuf> = None;
    let mut manifest_path: Option<PathBuf> = None;
    let mut candidate_path: Option<PathBuf> = None;
    let mut target_path: Option<PathBuf> = None;
    let mut keyring_path: Option<PathBuf> = None;
    let mut inline_public_keys: Vec<(String, String)> = Vec::new();
    let mut current_version: Option<String> = None;
    let mut expected_target_triple: Option<String> = None;
    let mut skip_health_check = false;
    let mut mldsa65_policy = crate::update::pq::policy_from_env()?;

    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--data-dir" => {
                data_dir = Some(iter.next().ok_or("--data-dir needs a value")?.into());
            }
            "--manifest" => {
                manifest_path = Some(iter.next().ok_or("--manifest needs a value")?.into());
            }
            "--candidate" => {
                candidate_path = Some(iter.next().ok_or("--candidate needs a value")?.into());
            }
            "--target" => {
                target_path = Some(iter.next().ok_or("--target needs a value")?.into());
            }
            "--keyring" => {
                keyring_path = Some(iter.next().ok_or("--keyring needs a value")?.into());
            }
            "--public-key" => {
                let raw = iter.next().ok_or("--public-key needs a value")?;
                let (key_id, encoded) = raw
                    .split_once('=')
                    .ok_or("--public-key must be formatted as <key_id>=<hex_or_base64>")?;
                if key_id.is_empty() || encoded.is_empty() {
                    return Err(
                        "--public-key must be formatted as <key_id>=<hex_or_base64>".to_owned()
                    );
                }
                inline_public_keys.push((key_id.to_owned(), encoded.to_owned()));
            }
            "--current-version" => {
                current_version = Some(iter.next().ok_or("--current-version needs a value")?);
            }
            "--target-triple" => {
                expected_target_triple = Some(iter.next().ok_or("--target-triple needs a value")?);
            }
            "--skip-health-check" => {
                skip_health_check = true;
            }
            "--mldsa65-policy" => {
                mldsa65_policy = Some(crate::update::pq::Policy::parse(
                    &iter.next().ok_or("--mldsa65-policy needs a value")?,
                )?);
            }
            other => return Err(format!("unknown argument {other}")),
        }
    }

    let data_dir = crate::config::resolve_data_dir(data_dir)?;
    let manifest_path = manifest_path.ok_or("signed update requires --manifest <path>")?;
    let candidate_path = candidate_path.ok_or("signed update requires --candidate <path>")?;
    let target_path = target_path.ok_or("signed update requires --target <path>")?;

    let trusted_keyring = default_trusted_keyring_path(&data_dir);
    if !inline_public_keys.is_empty() && !allow_untrusted_keys {
        return Err(format!(
            "--public-key is disabled by default; install an owner-only trusted keyring at {} \
             (or set {ALLOW_UNTRUSTED_UPDATE_KEYS_ENV}=1 for dev/testing only)",
            trusted_keyring.display()
        ));
    }

    let resolved_keyring_path = match keyring_path {
        Some(path) => {
            let abs = std::path::absolute(&path).map_err(|e| format!("keyring path: {e}"))?;
            if !allow_untrusted_keys && abs != trusted_keyring {
                return Err(format!(
                    "--keyring must point to the pinned trusted keyring {} \
                     (set {ALLOW_UNTRUSTED_UPDATE_KEYS_ENV}=1 for dev/testing overrides)",
                    trusted_keyring.display()
                ));
            }
            Some(abs)
        }
        None if inline_public_keys.is_empty() => {
            if fs::symlink_metadata(&trusted_keyring).is_ok() {
                Some(trusted_keyring)
            } else {
                return Err(format!(
                    "signed update requires an owner-only trusted keyring at {}",
                    trusted_keyring.display()
                ));
            }
        }
        None => None,
    };

    let current_version = current_version.unwrap_or_else(|| {
        let host_ver = goat2_host_kit::build_info::version();
        let candidate = host_ver
            .strip_prefix("goat2-v")
            .or_else(|| host_ver.strip_prefix("goat2-dryrun-v"))
            .unwrap_or(&host_ver);
        if SemVer::parse(candidate).is_ok() {
            candidate.to_owned()
        } else {
            "0.0.0".to_owned()
        }
    });
    let expected_target_triple = expected_target_triple.unwrap_or_else(current_target_triple);

    Ok(SignedUpdateCliOptions {
        data_dir,
        manifest_path: std::path::absolute(&manifest_path)
            .map_err(|e| format!("manifest path: {e}"))?,
        candidate_path: std::path::absolute(&candidate_path)
            .map_err(|e| format!("candidate path: {e}"))?,
        target_path: std::path::absolute(&target_path).map_err(|e| format!("target path: {e}"))?,
        keyring_path: resolved_keyring_path,
        inline_public_keys,
        current_version,
        expected_target_triple,
        skip_health_check,
        allow_untrusted_keys,
        mldsa65_policy,
    })
}

/// Decode a 32-byte Ed25519 public key from 64-char hex or base64 (standard or URL-safe).
pub fn decode_ed25519_public_key(
    encoded: &str,
) -> Result<[u8; ED25519_PUBLIC_KEY_LEN], UpdaterError> {
    if encoded.is_empty() || encoded.len() > 128 || !encoded.is_ascii() {
        return Err(UpdaterError::InvalidKeyring(
            "malformed Ed25519 public key encoding",
        ));
    }
    if encoded.len() == ED25519_PUBLIC_KEY_LEN * 2
        && encoded.bytes().all(|b| b.is_ascii_hexdigit())
        && let Some(bytes) = decode_hex_fixed::<ED25519_PUBLIC_KEY_LEN>(encoded)
    {
        return Ok(bytes);
    }
    for engine in [&STANDARD, &STANDARD_NO_PAD, &URL_SAFE, &URL_SAFE_NO_PAD] {
        if let Ok(decoded) = engine.decode(encoded)
            && decoded.len() == ED25519_PUBLIC_KEY_LEN
        {
            let mut out = [0u8; ED25519_PUBLIC_KEY_LEN];
            out.copy_from_slice(&decoded);
            return Ok(out);
        }
    }
    Err(UpdaterError::InvalidKeyring(
        "malformed Ed25519 public key encoding",
    ))
}

fn read_regular_metadata_file(path: &Path, action: &'static str) -> Result<Vec<u8>, UpdaterError> {
    let meta = fs::symlink_metadata(path).map_err(|source| UpdaterError::Io { action, source })?;
    if meta.file_type().is_symlink() {
        return Err(UpdaterError::UnsafePath {
            path: path.to_path_buf(),
            reason: "symlink metadata file rejected",
        });
    }
    if !meta.file_type().is_file() {
        return Err(UpdaterError::UnsafePath {
            path: path.to_path_buf(),
            reason: "metadata path is not a regular file",
        });
    }
    let file = open_regular_readonly_nofollow(path)?;
    let mut bytes = Vec::new();
    file.take(MAX_METADATA_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| UpdaterError::Io { action, source })?;
    if bytes.len() as u64 > MAX_METADATA_FILE_BYTES {
        return Err(UpdaterError::SizeMismatch {
            expected: MAX_METADATA_FILE_BYTES,
            actual: bytes.len() as u64,
        });
    }
    Ok(bytes)
}

/// Load and strictly parse an [`UpdateManifest`] JSON file (rejecting symlinks and unknown fields).
pub fn load_manifest_from_file(path: &Path) -> Result<UpdateManifest, UpdaterError> {
    let bytes = read_regular_metadata_file(path, "read update manifest")?;
    serde_json::from_slice::<UpdateManifest>(&bytes).map_err(|_| UpdaterError::InvalidManifest {
        field: "manifest",
        reason: "invalid JSON or unknown manifest fields",
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KeyringFileEntry {
    key_id: String,
    public_key: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum KeyringFileFormat {
    List(Vec<KeyringFileEntry>),
    Wrapped { keys: Vec<KeyringFileEntry> },
}

/// Load a pinned [`TrustedKeyring`] from an owner-only regular non-symlink JSON keyring file
/// (either an array of `{ "key_id", "public_key" }` objects or `{ "keys": [...] }`).
///
/// On Unix, rejects group- or world-writable keyring files (`mode & 0o022 != 0`).
pub fn load_keyring_from_file(path: &Path) -> Result<TrustedKeyring, UpdaterError> {
    let meta = fs::symlink_metadata(path).map_err(|source| UpdaterError::Io {
        action: "stat signing keyring",
        source,
    })?;
    if meta.file_type().is_symlink() {
        return Err(UpdaterError::UnsafePath {
            path: path.to_path_buf(),
            reason: "symlink keyring file rejected",
        });
    }
    if !meta.file_type().is_file() {
        return Err(UpdaterError::UnsafePath {
            path: path.to_path_buf(),
            reason: "keyring path is not a regular file",
        });
    }
    let file = open_regular_readonly_nofollow(path)?;
    // Windows: the keyring decides which keys an update trusts, so nobody but this user, SYSTEM and
    // Administrators may be able to change it (issue #4762), the rule the Unix branch below applies with
    // the owner and mode bits. The check reads the descriptor on a pinned handle of the same file.
    #[cfg(windows)]
    {
        use goat2_host_kit::owner_acl::{Kind, Pinned};
        let pinned =
            Pinned::open_readonly(path, Kind::File).map_err(|source| UpdaterError::Io {
                action: "pin signing keyring",
                source,
            })?;
        let same = pinned.same_file(&file).map_err(|source| UpdaterError::Io {
            action: "compare signing keyring handles",
            source,
        })?;
        if !same {
            return Err(UpdaterError::UnsafePath {
                path: path.to_path_buf(),
                reason: "keyring file changed while it was opened",
            });
        }
        let writer = pinned.foreign_writer().map_err(|source| UpdaterError::Io {
            action: "read signing keyring ACL",
            source,
        })?;
        if writer.is_some() {
            return Err(UpdaterError::UnsafePath {
                path: path.to_path_buf(),
                reason: "trusted keyring file must not be writable by other accounts",
            });
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let fmeta = file.metadata().map_err(|source| UpdaterError::Io {
            action: "fstat signing keyring",
            source,
        })?;
        if !fmeta.file_type().is_file() {
            return Err(UpdaterError::UnsafePath {
                path: path.to_path_buf(),
                reason: "opened keyring descriptor is not a regular file",
            });
        }
        // SAFETY: `geteuid` is an immutable process identity query with no memory side effects.
        let current_uid = unsafe { libc::geteuid() };
        let owner_uid = fmeta.uid();
        if owner_uid != current_uid && owner_uid != 0 {
            return Err(UpdaterError::UnsafePath {
                path: path.to_path_buf(),
                reason: "trusted keyring file must be owned by the current user or root",
            });
        }
        if fmeta.permissions().mode() & 0o022 != 0 {
            return Err(UpdaterError::UnsafePath {
                path: path.to_path_buf(),
                reason: "trusted keyring file must not be group- or world-writable",
            });
        }
    }
    let mut bytes = Vec::new();
    file.take(MAX_METADATA_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| UpdaterError::Io {
            action: "read signing keyring",
            source,
        })?;
    if bytes.len() as u64 > MAX_METADATA_FILE_BYTES {
        return Err(UpdaterError::SizeMismatch {
            expected: MAX_METADATA_FILE_BYTES,
            actual: bytes.len() as u64,
        });
    }
    let parsed: KeyringFileFormat = serde_json::from_slice(&bytes)
        .map_err(|_| UpdaterError::InvalidKeyring("invalid keyring JSON"))?;
    let entries = match parsed {
        KeyringFileFormat::List(list) | KeyringFileFormat::Wrapped { keys: list } => list,
    };
    let mut keys = Vec::with_capacity(entries.len());
    for entry in entries {
        keys.push(TrustedSigningKey {
            key_id: entry.key_id,
            public_key: decode_ed25519_public_key(&entry.public_key)?,
        });
    }
    TrustedKeyring::new(keys)
}

fn build_keyring_from_cli(
    options: &SignedUpdateCliOptions,
) -> Result<TrustedKeyring, UpdaterError> {
    if !options.allow_untrusted_keys {
        if !options.inline_public_keys.is_empty() {
            return Err(UpdaterError::InvalidKeyring(
                "inline --public-key is disabled unless GOAT2_ALLOW_UNTRUSTED_UPDATE_KEYS=1",
            ));
        }
        let trusted = default_trusted_keyring_path(&options.data_dir);
        if options.keyring_path.as_deref() != Some(trusted.as_path()) {
            return Err(UpdaterError::UnsafePath {
                path: options.keyring_path.clone().unwrap_or(trusted),
                reason: "keyring path must match pinned <data_dir>/release-keyring.json",
            });
        }
    }
    let mut keys: Vec<TrustedSigningKey> = Vec::new();
    if let Some(keyring_path) = &options.keyring_path {
        let from_file = load_keyring_from_file(keyring_path)?;
        keys.extend(from_file.keys.into_values());
    }
    for (key_id, encoded) in &options.inline_public_keys {
        keys.push(TrustedSigningKey {
            key_id: key_id.clone(),
            public_key: decode_ed25519_public_key(encoded)?,
        });
    }
    TrustedKeyring::new(keys)
}

#[cfg(unix)]
const FORBIDDEN_TARGET_DIR_PREFIXES: &[&str] = &[
    "/etc",
    "/private/etc",
    "/System",
    "/Library",
    "/sbin",
    "/usr/sbin",
    "/bin",
    "/usr/bin",
    "/boot",
    "/proc",
    "/sys",
    "/dev",
];

fn validate_cli_target_path(target_path: &Path, data_dir: &Path) -> Result<(), UpdaterError> {
    let (parent, _) = split_target_parent_and_name(target_path)?;

    let parent_meta = fs::symlink_metadata(parent).map_err(|source| UpdaterError::Io {
        action: "stat target parent directory",
        source,
    })?;
    if parent_meta.file_type().is_symlink() || !parent_meta.file_type().is_dir() {
        return Err(UpdaterError::UnsafePath {
            path: parent.to_path_buf(),
            reason: "target parent must be a real directory (not a symlink)",
        });
    }

    let target_meta = fs::symlink_metadata(target_path).map_err(|source| UpdaterError::Io {
        action: "stat target binary",
        source,
    })?;
    if target_meta.file_type().is_symlink() {
        return Err(UpdaterError::UnsafePath {
            path: target_path.to_path_buf(),
            reason: "symlink target rejected",
        });
    }
    if !target_meta.file_type().is_file() {
        return Err(UpdaterError::UnsafePath {
            path: target_path.to_path_buf(),
            reason: "target must be an existing regular file",
        });
    }

    let canon_parent = fs::canonicalize(parent).map_err(|source| UpdaterError::Io {
        action: "canonicalize target parent directory",
        source,
    })?;

    #[cfg(unix)]
    {
        if canon_parent == Path::new("/") {
            return Err(UpdaterError::UnsafePath {
                path: target_path.to_path_buf(),
                reason: "refusing to overwrite binary directly in filesystem root",
            });
        }
        for forbidden in FORBIDDEN_TARGET_DIR_PREFIXES {
            if canon_parent.starts_with(forbidden) {
                return Err(UpdaterError::UnsafePath {
                    path: target_path.to_path_buf(),
                    reason: "refusing to update target inside protected system directory",
                });
            }
        }
    }

    let mut allowed_prefixes: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(exe_dir) = exe.parent()
    {
        allowed_prefixes.push(fs::canonicalize(exe_dir).unwrap_or_else(|_| exe_dir.to_path_buf()));
    }
    allowed_prefixes.push(fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf()));
    if let Some(home) = crate::config::home_dir() {
        allowed_prefixes.push(fs::canonicalize(&home).unwrap_or(home));
    }
    #[cfg(unix)]
    {
        for prefix in ["/usr/local/bin", "/opt"] {
            let p = Path::new(prefix);
            if p.exists() {
                allowed_prefixes.push(fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()));
            }
        }
    }

    if !allowed_prefixes
        .iter()
        .any(|prefix| canon_parent.starts_with(prefix))
    {
        return Err(UpdaterError::UnsafePath {
            path: target_path.to_path_buf(),
            reason: "target binary must reside in current executable directory, data-dir, home, or an allowed install prefix",
        });
    }

    Ok(())
}

fn default_binary_health_check(installed: &Path, expected_version: &str) -> Result<(), String> {
    let program = installed
        .to_str()
        .ok_or_else(|| "installed binary path is not valid UTF-8".to_owned())?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    // Windows: a scanner may hold the just-installed binary for a moment (os error 5/32/33, #4763).
    let mut lock_waits = crate::lock_retry::BACKOFF.iter();
    let output = loop {
        // std output()'s stdio; each attempt spawns under the host's spawn lock
        // (goat2_engine_api::spawn_guard), the wait and the retry sleep outside it.
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        let mut probe = std::process::Command::new(program);
        probe.no_console_window();
        probe
            .arg("version")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        match goat2_engine_api::spawn_guard::spawn_locked(|| probe.spawn())
            .and_then(std::process::Child::wait_with_output)
        {
            Err(err) if err.raw_os_error() == Some(26) && std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(err) if crate::lock_retry::is_transient_lock(&err) => match lock_waits.next() {
                Some(wait) => std::thread::sleep(*wait),
                None => return Err(format!("failed to execute updated binary: {err}")),
            },
            result => {
                break result.map_err(|err| format!("failed to execute updated binary: {err}"))?;
            }
        }
    };
    if !output.status.success() {
        return Err(format!(
            "updated binary `version` exited with status {}",
            output.status
        ));
    }
    let body: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|_| "updated binary `version` returned invalid JSON".to_owned())?;
    let reported = body["version"]
        .as_str()
        .ok_or_else(|| "updated binary `version` JSON missing `version` string".to_owned())?;
    if reported != expected_version {
        return Err(format!(
            "updated binary reported version `{reported}`, expected `{expected_version}`"
        ));
    }
    Ok(())
}

/// ML-DSA-65 gate of the signed manifest pipeline. Its manifests carry an Ed25519 signature only,
/// so they are accepted only where the policy is prefer (phase 1: Ed25519 alone is acceptable);
/// stable builds and hosts set to require refuse them before anything is read or staged.
pub fn signed_manifest_mldsa_gate(
    channel: Option<crate::update::release_source::Channel>,
    requested: Option<crate::update::pq::Policy>,
) -> Result<(), UpdaterError> {
    match crate::update::pq::policy_for(channel, requested).map_err(UpdaterError::MlDsaPolicy)? {
        crate::update::pq::Policy::Prefer => Ok(()),
        crate::update::pq::Policy::Require => Err(UpdaterError::MlDsaRequired),
    }
}

fn signed_manifest_mldsa_gate_here(options: &SignedUpdateCliOptions) -> Result<(), UpdaterError> {
    signed_manifest_mldsa_gate(
        crate::update::release_source::channel_of(&goat2_host_kit::build_info::version()),
        options.mldsa65_policy,
    )
}

/// Execute an Ed25519-signed atomic binary update from CLI options using the default post-swap
/// health check (or skipping the subprocess health check if `skip_health_check` is set).
pub fn run_signed_cli_update(
    options: &SignedUpdateCliOptions,
) -> Result<UpdateReceipt, UpdaterError> {
    signed_manifest_mldsa_gate_here(options)?;
    validate_cli_target_path(&options.target_path, &options.data_dir)?;
    let skip = options.skip_health_check;
    let manifest = load_manifest_from_file(&options.manifest_path)?;
    let expected_version = manifest.version.clone();
    let keyring = build_keyring_from_cli(options)?;
    AtomicBinaryUpdater::new().stage_and_apply(
        &options.target_path,
        &options.candidate_path,
        &manifest,
        &keyring,
        &options.current_version,
        &options.expected_target_triple,
        |installed| {
            if skip {
                Ok(())
            } else {
                default_binary_health_check(installed, &expected_version)
            }
        },
    )
}

/// Execute an Ed25519-signed atomic binary update from CLI options with a custom post-swap
/// health-check callback.
pub fn run_signed_cli_update_with_health_check<F>(
    options: &SignedUpdateCliOptions,
    health_check: F,
) -> Result<UpdateReceipt, UpdaterError>
where
    F: FnOnce(&Path) -> Result<(), String>,
{
    signed_manifest_mldsa_gate_here(options)?;
    validate_cli_target_path(&options.target_path, &options.data_dir)?;
    let manifest = load_manifest_from_file(&options.manifest_path)?;
    let keyring = build_keyring_from_cli(options)?;
    AtomicBinaryUpdater::new().stage_and_apply(
        &options.target_path,
        &options.candidate_path,
        &manifest,
        &keyring,
        &options.current_version,
        &options.expected_target_triple,
        health_check,
    )
}

fn remove_if_exists(path: &Path, action: &'static str) -> Result<(), UpdaterError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(UpdaterError::Io { action, source }),
    }
}

fn sync_parent_dir(path: &Path) {
    #[cfg(unix)]
    if let Some(parent) = path.parent()
        && let Ok(dir) = File::open(parent)
    {
        let _ = dir.sync_all();
    }
    #[cfg(not(unix))]
    let _ = path;
}

#[cfg(test)]
#[cfg(all(test, windows))]
#[path = "updater_windows_tests.rs"]
mod windows_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use ring::rand::SystemRandom;
    use ring::signature::{Ed25519KeyPair, KeyPair};

    fn generate_test_key(key_id: &str) -> (Ed25519KeyPair, TrustedSigningKey) {
        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let mut pub_bytes = [0u8; ED25519_PUBLIC_KEY_LEN];
        pub_bytes.copy_from_slice(pair.public_key().as_ref());
        let trusted = TrustedSigningKey {
            key_id: key_id.to_owned(),
            public_key: pub_bytes,
        };
        (pair, trusted)
    }

    fn sha256_hex(bytes: &[u8]) -> String {
        let digest: [u8; 32] = Sha256::digest(bytes).into();
        encode_lowercase_hex(&digest)
    }

    fn sign_manifest(
        version: &str,
        target_triple: &str,
        payload: &[u8],
        key_id: &str,
        pair: &Ed25519KeyPair,
    ) -> UpdateManifest {
        let mut manifest = UpdateManifest {
            version: version.to_owned(),
            target_triple: target_triple.to_owned(),
            size_bytes: payload.len() as u64,
            sha256: sha256_hex(payload),
            key_id: key_id.to_owned(),
            signature_ed25519: String::new(),
        };
        let sig = pair.sign(&manifest.canonical_signing_bytes());
        manifest.signature_ed25519 = STANDARD.encode(sig.as_ref());
        manifest
    }

    #[test]
    fn valid_signed_update_replaces_target_atomically_and_returns_receipt() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("goat2-host");
        let candidate = dir.path().join("goat2-host.new");
        let old_bytes = b"old-host-binary-v1";
        let new_bytes = b"new-host-binary-v2-verified";
        fs::write(&target, old_bytes).unwrap();
        fs::write(&candidate, new_bytes).unwrap();

        let (pair, trusted) = generate_test_key("release-key-2026");
        let keyring = TrustedKeyring::new([trusted]).unwrap();
        let manifest = sign_manifest(
            "2.1.0",
            "aarch64-apple-darwin",
            new_bytes,
            "release-key-2026",
            &pair,
        );

        let receipt = AtomicBinaryUpdater::new()
            .stage_and_apply(
                &target,
                &candidate,
                &manifest,
                &keyring,
                "2.0.0",
                "aarch64-apple-darwin",
                |installed| {
                    assert_eq!(fs::read(installed).unwrap(), new_bytes);
                    Ok(())
                },
            )
            .unwrap();

        assert_eq!(receipt.version, "2.1.0");
        assert_eq!(receipt.sha256, manifest.sha256);
        assert_eq!(receipt.size_bytes, new_bytes.len() as u64);
        assert_eq!(receipt.key_id, "release-key-2026");
        assert_eq!(fs::read(&target).unwrap(), new_bytes);

        // No temporary staged or rollback files left behind.
        let leftovers: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                name.contains(".stage.") || name.contains(".rollback.")
            })
            .collect();
        assert!(leftovers.is_empty());
    }

    #[test]
    fn sha256_mismatch_fails_closed_leaving_target_untouched_and_staging_cleaned() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("goat2-host");
        let candidate = dir.path().join("goat2-host.new");
        let old_bytes = b"original-binary-contents";
        let signed_bytes = b"expected-signed-payload!";
        let tampered_bytes = b"TAMPERED-signed-payload!"; // same length, different hash
        assert_eq!(signed_bytes.len(), tampered_bytes.len());

        fs::write(&target, old_bytes).unwrap();
        fs::write(&candidate, tampered_bytes).unwrap();

        let (pair, trusted) = generate_test_key("key-1");
        let keyring = TrustedKeyring::new([trusted]).unwrap();
        let manifest = sign_manifest(
            "2.1.1",
            "x86_64-unknown-linux-gnu",
            signed_bytes,
            "key-1",
            &pair,
        );

        let err = AtomicBinaryUpdater::new()
            .stage_and_apply(
                &target,
                &candidate,
                &manifest,
                &keyring,
                "2.1.0",
                "x86_64-unknown-linux-gnu",
                |_| Ok(()),
            )
            .unwrap_err();
        assert!(matches!(err, UpdaterError::Sha256Mismatch { .. }));
        assert_eq!(fs::read(&target).unwrap(), old_bytes);

        // Staged temp file cleaned up.
        let staged_leftovers = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".stage."))
            .count();
        assert_eq!(staged_leftovers, 0);
    }

    #[test]
    fn size_mismatch_fails_closed_leaving_target_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("goat2-host");
        let candidate = dir.path().join("goat2-host.new");
        let old_bytes = b"original-binary";
        let signed_bytes = b"expected-payload";
        let short_bytes = b"short";

        fs::write(&target, old_bytes).unwrap();
        fs::write(&candidate, short_bytes).unwrap();

        let (pair, trusted) = generate_test_key("key-1");
        let keyring = TrustedKeyring::new([trusted]).unwrap();
        let manifest = sign_manifest(
            "2.1.2",
            "aarch64-apple-darwin",
            signed_bytes,
            "key-1",
            &pair,
        );

        let err = AtomicBinaryUpdater::new()
            .stage_and_apply(
                &target,
                &candidate,
                &manifest,
                &keyring,
                "2.1.1",
                "aarch64-apple-darwin",
                |_| Ok(()),
            )
            .unwrap_err();
        assert!(matches!(err, UpdaterError::SizeMismatch { .. }));
        assert_eq!(fs::read(&target).unwrap(), old_bytes);
    }

    #[test]
    fn invalid_signature_and_tampered_metadata_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("goat2-host");
        let candidate = dir.path().join("goat2-host.new");
        let old_bytes = b"old-binary";
        let new_bytes = b"new-binary";
        fs::write(&target, old_bytes).unwrap();
        fs::write(&candidate, new_bytes).unwrap();

        let (pair, trusted) = generate_test_key("key-1");
        let (other_pair, _) = generate_test_key("key-1");
        let keyring = TrustedKeyring::new([trusted]).unwrap();

        // Wrong signing key produces invalid signature.
        let bad_sig_manifest = sign_manifest(
            "2.2.0",
            "aarch64-apple-darwin",
            new_bytes,
            "key-1",
            &other_pair,
        );
        let err = AtomicBinaryUpdater::new()
            .stage_and_apply(
                &target,
                &candidate,
                &bad_sig_manifest,
                &keyring,
                "2.1.0",
                "aarch64-apple-darwin",
                |_| Ok(()),
            )
            .unwrap_err();
        assert!(matches!(err, UpdaterError::InvalidSignature));
        assert_eq!(fs::read(&target).unwrap(), old_bytes);

        // Tampered version after signing fails closed.
        let mut tampered_version =
            sign_manifest("2.2.0", "aarch64-apple-darwin", new_bytes, "key-1", &pair);
        tampered_version.version = "2.2.1".to_owned();
        assert!(matches!(
            verify_manifest_signature(&tampered_version, &keyring).unwrap_err(),
            UpdaterError::InvalidSignature
        ));

        // Tampered target_triple after signing fails closed.
        let mut tampered_triple =
            sign_manifest("2.2.0", "aarch64-apple-darwin", new_bytes, "key-1", &pair);
        tampered_triple.target_triple = "x86_64-unknown-linux-gnu".to_owned();
        assert!(matches!(
            verify_manifest_signature(&tampered_triple, &keyring).unwrap_err(),
            UpdaterError::InvalidSignature
        ));
    }

    #[test]
    fn unknown_key_id_empty_keyring_and_zero_pubkey_fail_closed() {
        // Empty keyring rejected.
        assert!(matches!(
            TrustedKeyring::new(Vec::<TrustedSigningKey>::new()).unwrap_err(),
            UpdaterError::InvalidKeyring(_)
        ));

        // All-zero public key rejected.
        assert!(matches!(
            TrustedKeyring::new([TrustedSigningKey {
                key_id: "zero".to_owned(),
                public_key: [0u8; ED25519_PUBLIC_KEY_LEN],
            }])
            .unwrap_err(),
            UpdaterError::InvalidKeyring(_)
        ));

        // Duplicate key_id rejected.
        let (pair, trusted1) = generate_test_key("dup");
        let (_, trusted2) = generate_test_key("dup");
        assert!(matches!(
            TrustedKeyring::new([trusted1.clone(), trusted2]).unwrap_err(),
            UpdaterError::InvalidKeyring(_)
        ));

        // Unknown key_id in manifest rejected fail-closed.
        let keyring = TrustedKeyring::new([trusted1]).unwrap();
        let manifest = sign_manifest(
            "2.3.0",
            "aarch64-apple-darwin",
            b"payload",
            "other-key",
            &pair,
        );
        assert!(matches!(
            verify_manifest_signature(&manifest, &keyring).unwrap_err(),
            UpdaterError::UnknownKeyId(id) if id == "other-key"
        ));
    }

    #[cfg(unix)]
    #[test]
    fn symlink_target_and_symlink_candidate_are_rejected() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let real_target = dir.path().join("real-target");
        let symlink_target = dir.path().join("link-target");
        let real_candidate = dir.path().join("real-candidate");
        let symlink_candidate = dir.path().join("link-candidate");

        let old_bytes = b"real-old-bytes";
        let new_bytes = b"real-new-bytes";
        fs::write(&real_target, old_bytes).unwrap();
        fs::write(&real_candidate, new_bytes).unwrap();
        symlink(&real_target, &symlink_target).unwrap();
        symlink(&real_candidate, &symlink_candidate).unwrap();

        let (pair, trusted) = generate_test_key("k1");
        let keyring = TrustedKeyring::new([trusted]).unwrap();
        let manifest = sign_manifest("2.4.0", "aarch64-apple-darwin", new_bytes, "k1", &pair);

        // Symlink target refused.
        let err = AtomicBinaryUpdater::new()
            .stage_and_apply(
                &symlink_target,
                &real_candidate,
                &manifest,
                &keyring,
                "2.3.0",
                "aarch64-apple-darwin",
                |_| Ok(()),
            )
            .unwrap_err();
        assert!(matches!(err, UpdaterError::UnsafePath { .. }));
        assert_eq!(fs::read(&real_target).unwrap(), old_bytes);

        // Symlink candidate refused.
        let err = AtomicBinaryUpdater::new()
            .stage_and_apply(
                &real_target,
                &symlink_candidate,
                &manifest,
                &keyring,
                "2.3.0",
                "aarch64-apple-darwin",
                |_| Ok(()),
            )
            .unwrap_err();
        assert!(matches!(err, UpdaterError::UnsafePath { .. }));
        assert_eq!(fs::read(&real_target).unwrap(), old_bytes);

        // Direct verify_file_sha256 refuses symlink candidate too.
        let err = verify_file_sha256(&symlink_candidate, &manifest.sha256, manifest.size_bytes)
            .unwrap_err();
        assert!(matches!(err, UpdaterError::UnsafePath { .. }));
    }

    #[test]
    fn health_check_failure_triggers_automatic_rollback() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("goat2-host");
        let candidate = dir.path().join("goat2-host.new");
        let old_bytes = b"known-good-previous-binary";
        let new_bytes = b"broken-post-swap-binary";
        fs::write(&target, old_bytes).unwrap();
        fs::write(&candidate, new_bytes).unwrap();

        let (pair, trusted) = generate_test_key("k-roll");
        let keyring = TrustedKeyring::new([trusted]).unwrap();
        let manifest = sign_manifest("2.5.0", "aarch64-apple-darwin", new_bytes, "k-roll", &pair);

        let err = AtomicBinaryUpdater::new()
            .stage_and_apply(
                &target,
                &candidate,
                &manifest,
                &keyring,
                "2.4.0",
                "aarch64-apple-darwin",
                |installed| {
                    // Confirm the swap did happen before health check ran.
                    assert_eq!(fs::read(installed).unwrap(), new_bytes);
                    Err("self-check exited with code 2".to_owned())
                },
            )
            .unwrap_err();

        assert!(matches!(
            err,
            UpdaterError::HealthCheckFailedRolledBack { ref reason }
                if reason == "self-check exited with code 2"
        ));
        // Exact original binary bytes restored.
        assert_eq!(fs::read(&target).unwrap(), old_bytes);
    }

    #[test]
    fn dropped_uncommitted_rollback_guard_restores_original_binary() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("goat2-host");
        let backup = dir.path().join(".goat2-host.rollback.test");
        let staged = dir.path().join(".goat2-host.stage.test");

        let original_bytes = b"exact-original-bytes-before-panic";
        let swapped_bytes = b"swapped-bytes-that-panicked";

        fs::write(&backup, original_bytes).unwrap();
        fs::write(&target, swapped_bytes).unwrap();
        fs::write(&staged, b"leftover").unwrap();

        {
            let _guard = UpdateRollbackGuard::new(
                target.clone(),
                Some(backup.clone()),
                Some(staged.clone()),
                true,
            );
            // Guard dropped without calling commit().
        }

        assert_eq!(fs::read(&target).unwrap(), original_bytes);
        assert!(!backup.exists());
        assert!(!staged.exists());
    }

    #[test]
    fn manifest_deny_unknown_fields_and_signature_encodings() {
        let (pair, trusted) = generate_test_key("enc-key");
        let keyring = TrustedKeyring::new([trusted]).unwrap();
        let payload = b"binary-bytes";

        let mut manifest =
            sign_manifest("2.6.0", "aarch64-apple-darwin", payload, "enc-key", &pair);
        // Hex-encoded 64-byte signature works.
        let sig = pair.sign(&manifest.canonical_signing_bytes());
        manifest.signature_ed25519 = encode_lowercase_hex(sig.as_ref());
        assert!(verify_manifest_signature(&manifest, &keyring).is_ok());

        // URL-safe no-pad base64 signature works.
        manifest.signature_ed25519 = URL_SAFE_NO_PAD.encode(sig.as_ref());
        assert!(verify_manifest_signature(&manifest, &keyring).is_ok());

        // Unknown JSON field rejected by deny_unknown_fields.
        let mut json = serde_json::to_value(&manifest).unwrap();
        json["extra_untrusted"] = serde_json::json!(true);
        assert!(serde_json::from_value::<UpdateManifest>(json).is_err());
    }

    #[test]
    fn downgrade_replay_and_cross_platform_manifests_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("goat2-host");
        let candidate = dir.path().join("goat2-host.new");
        let old_bytes = b"current-host-binary";
        let new_bytes = b"signed-candidate-binary";
        fs::write(&target, old_bytes).unwrap();
        fs::write(&candidate, new_bytes).unwrap();

        let (pair, trusted) = generate_test_key("k-ver");
        let keyring = TrustedKeyring::new([trusted]).unwrap();

        // 1. Downgrade (2.5.0 -> 2.4.9) fails closed before touching target.
        let downgrade = sign_manifest("2.4.9", "aarch64-apple-darwin", new_bytes, "k-ver", &pair);
        let err = AtomicBinaryUpdater::new()
            .stage_and_apply(
                &target,
                &candidate,
                &downgrade,
                &keyring,
                "2.5.0",
                "aarch64-apple-darwin",
                |_| Ok(()),
            )
            .unwrap_err();
        assert!(matches!(
            err,
            UpdaterError::DowngradeOrReplayRejected { .. }
        ));
        assert_eq!(fs::read(&target).unwrap(), old_bytes);

        // 2. Same-version replay (2.5.0 -> 2.5.0) fails closed.
        let replay = sign_manifest("2.5.0", "aarch64-apple-darwin", new_bytes, "k-ver", &pair);
        let err = AtomicBinaryUpdater::new()
            .stage_and_apply(
                &target,
                &candidate,
                &replay,
                &keyring,
                "2.5.0",
                "aarch64-apple-darwin",
                |_| Ok(()),
            )
            .unwrap_err();
        assert!(matches!(
            err,
            UpdaterError::DowngradeOrReplayRejected { .. }
        ));

        // 3. Prerelease downgrade (2.5.0 -> 2.5.0-rc.1) rejected; upgrade (2.5.0-rc.1 -> 2.5.0) allowed.
        let pre_down = sign_manifest(
            "2.5.0-rc.1",
            "aarch64-apple-darwin",
            new_bytes,
            "k-ver",
            &pair,
        );
        assert!(matches!(
            AtomicBinaryUpdater::new()
                .stage_and_apply(
                    &target,
                    &candidate,
                    &pre_down,
                    &keyring,
                    "2.5.0",
                    "aarch64-apple-darwin",
                    |_| Ok(()),
                )
                .unwrap_err(),
            UpdaterError::DowngradeOrReplayRejected { .. }
        ));
        assert!(ensure_strict_upgrade("2.5.0-rc.1", "2.5.0").is_ok());
        assert!(ensure_strict_upgrade("2.5.0-rc.2", "2.5.0-rc.10").is_ok());

        // 4. Cross-platform target triple mismatch fails closed before touching disk.
        let linux_manifest = sign_manifest(
            "2.6.0",
            "x86_64-unknown-linux-gnu",
            new_bytes,
            "k-ver",
            &pair,
        );
        let err = AtomicBinaryUpdater::new()
            .stage_and_apply(
                &target,
                &candidate,
                &linux_manifest,
                &keyring,
                "2.5.0",
                "aarch64-apple-darwin",
                |_| Ok(()),
            )
            .unwrap_err();
        assert!(matches!(
            err,
            UpdaterError::TargetTripleMismatch { ref expected, ref actual }
                if expected == "aarch64-apple-darwin" && actual == "x86_64-unknown-linux-gnu"
        ));
        assert_eq!(fs::read(&target).unwrap(), old_bytes);
    }

    #[test]
    fn rename_aside_swap_replaces_target_and_cleans_old_when_unlocked() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("goat2-host.exe");
        let staged = dir.path().join(".goat2-host.exe.stage.1");
        let old = stale_old_binary_path(&target).unwrap();
        assert_eq!(old, dir.path().join("goat2-host.exe.old"));

        // Pre-seed a stale `.old` file from an earlier run to ensure it gets cleaned before swap.
        fs::write(&old, b"very-old-v0").unwrap();
        fs::write(&target, b"active-v1").unwrap();
        fs::write(&staged, b"new-v2").unwrap();

        replace_active_executable_via_rename_aside(&staged, &target, &old).unwrap();

        assert_eq!(fs::read(&target).unwrap(), b"new-v2");
        assert!(!staged.exists());
        assert!(!old.exists(), "unlocked .old should be removed after swap");
    }

    #[test]
    fn rename_aside_swap_restores_old_binary_when_staged_move_fails() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("goat2-host.exe");
        let missing_staged = dir.path().join(".goat2-host.exe.stage.missing");
        let old = stale_old_binary_path(&target).unwrap();

        fs::write(&target, b"precious-v1-binary").unwrap();

        let err =
            replace_active_executable_via_rename_aside(&missing_staged, &target, &old).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
        assert_eq!(
            fs::read(&target).unwrap(),
            b"precious-v1-binary",
            "original binary must be restored when moving staged file fails"
        );
        assert!(!old.exists());
    }

    #[test]
    fn cleanup_stale_old_binary_removes_regular_file_handles_absent_and_refuses_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("goat2-host.exe");
        let old = stale_old_binary_path(&target).unwrap();

        // Absent `.old` succeeds with Ok(false).
        assert!(!cleanup_stale_old_binary(&target).unwrap());

        // Existing regular `.old` file is removed cleanly and returns Ok(true).
        fs::write(&old, b"stale-binary").unwrap();
        assert!(cleanup_stale_old_binary(&target).unwrap());
        assert!(!old.exists());

        // Symlink `.old` is refused fail-closed without touching its target.
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let victim = dir.path().join("do-not-delete");
            fs::write(&victim, b"keep-me").unwrap();
            symlink(&victim, &old).unwrap();

            let err = cleanup_stale_old_binary(&target).unwrap_err();
            assert!(matches!(err, UpdaterError::UnsafePath { .. }));
            assert_eq!(fs::read(&victim).unwrap(), b"keep-me");
        }
    }

    #[test]
    fn locked_old_binary_during_rollback_uses_unique_sibling_and_cleans_up_on_next_boot() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("goat2-host.exe");
        let backup = dir.path().join(".goat2-host.exe.rollback.1");
        let old = stale_old_binary_path(&target).unwrap();

        // Simulate post-swap state on Windows where the original running `.exe` is still locked
        // at `goat2-host.exe.old`, the broken new binary sits at `goat2-host.exe`, and we are
        // rolling back from `backup` onto `target`.
        fs::write(&old, b"original-running-v1-locked").unwrap();
        fs::write(&target, b"broken-v2-binary").unwrap();
        fs::write(&backup, b"original-good-v1-backup").unwrap();

        replace_active_executable_via_rename_aside_with_remover(&backup, &target, &old, |path| {
            if path == old {
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "simulated Windows ERROR_SHARING_VIOLATION on locked .old",
                ))
            } else {
                // Keep the fallback aside path on disk as if locked too, so we can assert
                // cleanup_stale_old_binary sweeps BOTH `.old` and `.old.<pid>-<nonce>`.
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "simulated lock on fallback aside path",
                ))
            }
        })
        .unwrap();

        // Original good binary is restored to `<target>`.
        assert_eq!(fs::read(&target).unwrap(), b"original-good-v1-backup");
        assert!(!backup.exists());
        // Locked `<target>.old` is untouched.
        assert_eq!(fs::read(&old).unwrap(), b"original-running-v1-locked");

        // Broken binary was moved aside to a sibling `<filename>.old.<pid>-<nonce>`.
        let fallback_prefix = format!("goat2-host.exe.old.{}-", std::process::id());
        let fallback_entries: Vec<PathBuf> = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with(&fallback_prefix))
            })
            .collect();
        assert_eq!(
            fallback_entries.len(),
            1,
            "expected unique fallback .old.<pid>-<nonce> sibling"
        );
        assert_eq!(fs::read(&fallback_entries[0]).unwrap(), b"broken-v2-binary");

        // On next boot, `cleanup_stale_old_binary` sweeps BOTH `.old` and `.old.<pid>-<nonce>`.
        assert!(cleanup_stale_old_binary(&target).unwrap());
        assert!(!old.exists());
        assert!(!fallback_entries[0].exists());
        assert!(!cleanup_stale_old_binary(&target).unwrap());
    }

    #[test]
    fn signed_cli_update_end_to_end_verifies_ed25519_and_replaces_binary() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("goat2-host");
        let candidate = dir.path().join("goat2-host.new");
        let manifest_path = dir.path().join("manifest.json");
        let keyring_path = default_trusted_keyring_path(dir.path());

        let old_bytes = b"#!/bin/sh\necho '{\"version\":\"2.0.0\"}'\n";
        let new_bytes = b"#!/bin/sh\necho '{\"version\":\"2.1.0\"}'\n";
        fs::write(&target, old_bytes).unwrap();
        fs::write(&candidate, new_bytes).unwrap();

        let (pair, trusted) = generate_test_key("cli-key-2026");
        let triple = current_target_triple();
        let manifest = sign_manifest("2.1.0", &triple, new_bytes, "cli-key-2026", &pair);
        fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
        fs::write(
            &keyring_path,
            serde_json::to_vec(&serde_json::json!([
                {
                    "key_id": trusted.key_id,
                    "public_key": encode_lowercase_hex(&trusted.public_key),
                }
            ]))
            .unwrap(),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&keyring_path, fs::Permissions::from_mode(0o600)).unwrap();
        }

        let args = vec![
            "--data-dir".into(),
            dir.path().to_string_lossy().into_owned(),
            "--manifest".into(),
            manifest_path.to_string_lossy().into_owned(),
            "--candidate".into(),
            candidate.to_string_lossy().into_owned(),
            "--target".into(),
            target.to_string_lossy().into_owned(),
            "--current-version".into(),
            "2.0.0".into(),
            "--target-triple".into(),
            triple,
        ];
        // R4-UPDATE-MLDSA: the manifest carries Ed25519 only, so a host set to require refuses it
        // through the real entry point and leaves the target untouched.
        let mut required = args.clone();
        required.extend(["--mldsa65-policy".to_owned(), "require".to_owned()]);
        let required = parse_signed_update_args_with_policy(required, false).unwrap();
        assert!(matches!(
            run_signed_cli_update_with_health_check(&required, |_| Ok(())),
            Err(UpdaterError::MlDsaRequired)
        ));
        #[cfg(unix)]
        assert!(matches!(
            run_signed_cli_update(&required),
            Err(UpdaterError::MlDsaRequired)
        ));
        assert_eq!(fs::read(&target).unwrap(), old_bytes);
        let mut bad = args.clone();
        bad.extend(["--mldsa65-policy".to_owned(), "off".to_owned()]);
        assert!(parse_signed_update_args_with_policy(bad, false).is_err());

        let opts = parse_signed_update_args_with_policy(args, false).unwrap();

        #[cfg(unix)]
        let receipt = run_signed_cli_update(&opts).unwrap();
        #[cfg(not(unix))]
        let receipt = run_signed_cli_update_with_health_check(&opts, |_| Ok(())).unwrap();

        assert_eq!(receipt.version, "2.1.0");
        assert_eq!(receipt.key_id, "cli-key-2026");
        assert_eq!(fs::read(&target).unwrap(), new_bytes);
    }

    /// R4-UPDATE-MLDSA: stable builds never take an Ed25519-only signed manifest, and cannot be
    /// lowered to prefer; nightly and local builds take it under prefer only.
    #[test]
    fn signed_manifest_updates_follow_the_ml_dsa_policy() {
        use crate::update::pq::Policy;
        use crate::update::release_source::Channel;
        assert!(matches!(
            signed_manifest_mldsa_gate(Some(Channel::Stable), None),
            Err(UpdaterError::MlDsaRequired)
        ));
        assert!(matches!(
            signed_manifest_mldsa_gate(Some(Channel::Stable), Some(Policy::Prefer)),
            Err(UpdaterError::MlDsaPolicy(_))
        ));
        for channel in [Some(Channel::Nightly), None] {
            assert!(signed_manifest_mldsa_gate(channel, None).is_ok());
            assert!(signed_manifest_mldsa_gate(channel, Some(Policy::Prefer)).is_ok());
            assert!(matches!(
                signed_manifest_mldsa_gate(channel, Some(Policy::Require)),
                Err(UpdaterError::MlDsaRequired)
            ));
        }
    }

    #[test]
    fn signed_cli_pins_trusted_keyring_and_validates_permissions_and_target() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("goat2-host");
        let candidate = dir.path().join("goat2-host.new");
        let manifest_path = dir.path().join("manifest.json");
        let keyring_path = default_trusted_keyring_path(dir.path());
        let arbitrary_keyring = dir.path().join("attacker-keyring.json");

        let old_bytes = b"old-v2.0.0";
        let new_bytes = b"new-v2.1.0";
        fs::write(&target, old_bytes).unwrap();
        fs::write(&candidate, new_bytes).unwrap();

        let (pair, trusted) = generate_test_key("pinned-2026");
        let triple = current_target_triple();
        let manifest = sign_manifest("2.1.0", &triple, new_bytes, "pinned-2026", &pair);
        fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
        let keyring_json = serde_json::to_vec(&serde_json::json!([
            {
                "key_id": trusted.key_id,
                "public_key": encode_lowercase_hex(&trusted.public_key),
            }
        ]))
        .unwrap();
        fs::write(&keyring_path, &keyring_json).unwrap();
        fs::write(&arbitrary_keyring, &keyring_json).unwrap();

        // 1. Inline --public-key is refused by default (production policy).
        let err = parse_signed_update_args_with_policy(
            vec![
                "--data-dir".into(),
                dir.path().to_string_lossy().into_owned(),
                "--manifest".into(),
                manifest_path.to_string_lossy().into_owned(),
                "--candidate".into(),
                candidate.to_string_lossy().into_owned(),
                "--target".into(),
                target.to_string_lossy().into_owned(),
                "--public-key".into(),
                format!("pinned-2026={}", encode_lowercase_hex(&trusted.public_key)),
            ],
            false,
        )
        .unwrap_err();
        assert!(err.contains("--public-key"), "unexpected err: {err}");

        // 2. Arbitrary --keyring outside `<data_dir>/release-keyring.json` is refused by default.
        let err = parse_signed_update_args_with_policy(
            vec![
                "--data-dir".into(),
                dir.path().to_string_lossy().into_owned(),
                "--manifest".into(),
                manifest_path.to_string_lossy().into_owned(),
                "--candidate".into(),
                candidate.to_string_lossy().into_owned(),
                "--target".into(),
                target.to_string_lossy().into_owned(),
                "--keyring".into(),
                arbitrary_keyring.to_string_lossy().into_owned(),
            ],
            false,
        )
        .unwrap_err();
        assert!(
            err.contains("pinned trusted keyring"),
            "unexpected err: {err}"
        );

        // 3. Group/world-writable keyring file and symlink keyring file are rejected on Unix.
        #[cfg(unix)]
        {
            use std::os::unix::fs::{PermissionsExt, symlink};

            fs::set_permissions(&keyring_path, fs::Permissions::from_mode(0o664)).unwrap();
            assert!(matches!(
                load_keyring_from_file(&keyring_path),
                Err(UpdaterError::UnsafePath { .. })
            ));
            fs::set_permissions(&keyring_path, fs::Permissions::from_mode(0o600)).unwrap();
            assert!(load_keyring_from_file(&keyring_path).is_ok());

            let link_keyring = dir.path().join("link-keyring.json");
            symlink(&keyring_path, &link_keyring).unwrap();
            assert!(matches!(
                load_keyring_from_file(&link_keyring),
                Err(UpdaterError::UnsafePath { .. })
            ));

            // 4. Symlink target, non-existent target, and protected system target are rejected.
            let link_target = dir.path().join("link-target");
            symlink(&target, &link_target).unwrap();
            assert!(matches!(
                validate_cli_target_path(&link_target, dir.path()),
                Err(UpdaterError::UnsafePath { .. })
            ));

            let missing_target = dir.path().join("does-not-exist");
            assert!(matches!(
                validate_cli_target_path(&missing_target, dir.path()),
                Err(UpdaterError::Io { .. })
            ));

            if Path::new("/etc/hosts").is_file() {
                assert!(matches!(
                    validate_cli_target_path(Path::new("/etc/hosts"), dir.path()),
                    Err(UpdaterError::UnsafePath { .. })
                ));
            }
        }

        // 5. Explicit dev/test opt-in (`allow_untrusted_keys = true`) permits inline `--public-key`.
        let dev_opts = parse_signed_update_args_with_policy(
            vec![
                "--data-dir".into(),
                dir.path().to_string_lossy().into_owned(),
                "--manifest".into(),
                manifest_path.to_string_lossy().into_owned(),
                "--candidate".into(),
                candidate.to_string_lossy().into_owned(),
                "--target".into(),
                target.to_string_lossy().into_owned(),
                "--public-key".into(),
                format!("pinned-2026={}", encode_lowercase_hex(&trusted.public_key)),
                "--current-version".into(),
                "2.0.0".into(),
                "--target-triple".into(),
                triple,
            ],
            true,
        )
        .unwrap();
        let receipt = run_signed_cli_update_with_health_check(&dev_opts, |_| Ok(())).unwrap();
        assert_eq!(receipt.version, "2.1.0");
    }

    #[test]
    fn signed_and_archive_update_arg_classification_disambiguates_public_key() {
        let s = |items: &[&str]| -> Vec<String> { items.iter().map(|i| (*i).to_owned()).collect() };

        // Archive update with --public-key classifies as archive, not signed.
        let archive_with_pub = s(&[
            "--archive",
            "/tmp/pkg.tar.gz",
            "--public-key",
            "/tmp/pub.key",
        ]);
        assert!(has_archive_update_args(&archive_with_pub));
        assert!(!has_signed_update_args(&archive_with_pub));

        // Base-url archive update with --public-key classifies as archive, not signed.
        let base_url_with_pub = s(&[
            "--base-url",
            "https://releases.example.com",
            "--public-key",
            "/tmp/pub.key",
        ]);
        assert!(has_archive_update_args(&base_url_with_pub));
        assert!(!has_signed_update_args(&base_url_with_pub));

        // Signed update with --manifest and --public-key classifies as signed.
        let signed_with_pub = s(&[
            "--manifest",
            "/tmp/m.json",
            "--public-key",
            "release-2026=AAAA",
        ]);
        assert!(!has_archive_update_args(&signed_with_pub));
        assert!(has_signed_update_args(&signed_with_pub));

        // Standalone --public-key without archive flags still classifies as signed (fails closed).
        let pub_only = s(&["--public-key", "release-2026=AAAA"]);
        assert!(!has_archive_update_args(&pub_only));
        assert!(has_signed_update_args(&pub_only));

        // Mixing --archive and --manifest triggers both detectors so dispatch rejects it.
        let mixed = s(&["--archive", "/tmp/pkg.tar.gz", "--manifest", "/tmp/m.json"]);
        assert!(has_archive_update_args(&mixed));
        assert!(has_signed_update_args(&mixed));
    }

    /// #4763: a swap that fails after the running binary moved aside, and whose restore fails too, must say
    /// so; before, the restore error was dropped and only the swap error was reported.
    #[test]
    fn rename_aside_reports_a_failed_restore() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (
            dir.path().join("staged.exe"),
            dir.path().join("goat2-host.exe"),
        );
        let old = dir.path().join("goat2-host.exe.old");
        fs::write(&from, b"new").unwrap();
        fs::write(&to, b"running").unwrap();
        let mut calls = 0;
        let err = replace_active_executable_via_rename_aside_with_ops(
            &from,
            &to,
            &old,
            |p| fs::remove_file(p),
            |a, b| {
                calls += 1;
                match calls {
                    1 => fs::rename(a, b),
                    2 => Err(std::io::Error::other("swap refused")),
                    _ => Err(std::io::Error::other("restore refused")),
                }
            },
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("swap refused"), "{err}");
        assert!(err.contains("restore refused"), "{err}");
        assert!(err.contains(&old.display().to_string()), "{err}");
    }
}
