//! Durable, namespace-isolated, positive-commit & pending-wipe state records (`M1-B`).
//!
//! Security & crash-safety model:
//! - Every bundle persisted by `sign_in` or `commit_refresh` carries a unique CSPRNG `commit_id`.
//! - `restore_session` requires **positive commit evidence**: the on-disk state record MUST be
//!   `StateRecord::Committed { commit_id }` matching the bundle's exact `commit_id`.
//! - Therefore, rollback safety NEVER relies on allocating or writing a new file after an I/O
//!   failure (e.g. `RLIMIT_FSIZE = 0` or ENOSPC):
//!   - If `save_session_with_commit` fails/panics after mutating storage, the on-disk state record
//!     still holds the previous `commit_id` (or `PendingWipe` / absent) and never matches the new
//!     bundle's `commit_id`.
//!   - If publishing `StateRecord::Committed { commit_id }` fails before `rename`, the old record
//!     remains intact and does not match `commit_id`.
//!   - If `sync_dir_fd` fails AFTER `rename` published `Committed { commit_id }`, zero-allocation
//!     `unlink` destroys the un-synced positive commit record (succeeding even under `RLIMIT_FSIZE=0`)
//!     so a cold restart sees no matching commit evidence and fails closed with `Conflict`.
//! - Requires a stable, absolute, app-private state directory (`mode & 0o022 == 0`, non-symlink),
//!   validated before every read, write, and clear—including when no state file exists.

use crate::cloud_auth_ffi::FfiCloudAuthError;
use crate::cloud_auth_ffi::marker_fs::{
    MAX_RECORD_BYTES, check_dir_trust_if_exists, ensure_trusted_state_dir, open_regular_readonly,
    open_trusted_state_dir_fd, random_temp_filename, require_parent_dir, sync_dir_fd,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

#[cfg(test)]
pub(crate) use crate::cloud_auth_ffi::marker_fs::FAIL_NEXT_DIR_SYNC;
#[cfg(all(test, unix))]
pub(crate) use crate::cloud_auth_ffi::marker_fs::platform_nofollow_nonblock_flags;

const RECORD_VERSION: u32 = 1;

#[cfg(test)]
pub(crate) static FAIL_RECORD_WRITES: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Durable per-namespace state record stored in `<state_dir>/cloud-auth-state-<sha256(ns)>.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StateRecord {
    /// Positive commit evidence authorizing restoration ONLY of the bundle with this `commit_id`.
    Committed { commit_id: String },
    /// A sign-out (`revoked = false`) or revocation (`revoked = true`) wipe is in progress or failed.
    PendingWipe { revoked: bool },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedStateRecord {
    v: u32,
    vault_namespace: String,
    state: PersistedStateTag,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    commit_id: Option<String>,
    #[serde(default)]
    revoked: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum PersistedStateTag {
    #[serde(rename = "committed")]
    Committed,
    #[serde(rename = "pending_wipe")]
    PendingWipe,
}

/// Generate a fresh 128-bit CSPRNG hex transaction/commit identifier.
pub(crate) fn generate_commit_id() -> Result<String, FfiCloudAuthError> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| FfiCloudAuthError::SecretStoreFailed {
        reason: "OS CSPRNG unavailable for cloud auth commit id".into(),
    })?;
    let mut hex = String::with_capacity(32);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    Ok(hex)
}

/// Resolve a stable, absolute, app-private state directory. Never falls back to temp directories.
pub(crate) fn resolve_state_dir(explicit: Option<String>) -> Result<PathBuf, FfiCloudAuthError> {
    if let Some(raw) = explicit {
        if raw.is_empty() || raw.chars().any(|c| c.is_control()) {
            return Err(FfiCloudAuthError::InvalidInput {
                reason: "invalid cloud auth state directory path".into(),
            });
        }
        let path = PathBuf::from(raw);
        if !path.is_absolute() {
            return Err(FfiCloudAuthError::InvalidInput {
                reason: "cloud auth state directory path must be absolute".into(),
            });
        }
        return Ok(path);
    }

    let resolved = env_abs_path("GOAT_CLOUD_AUTH_STATE_DIR")
        .or_else(|| env_abs_path("XDG_STATE_HOME").map(|p| p.join("goat2").join("cloud-auth")))
        .or_else(|| {
            env_abs_path("HOME").map(|p| {
                p.join(".local")
                    .join("state")
                    .join("goat2")
                    .join("cloud-auth")
            })
        })
        .or_else(|| env_abs_path("LOCALAPPDATA").map(|p| p.join("goat2").join("cloud-auth")));

    resolved.ok_or_else(|| FfiCloudAuthError::InvalidInput {
        reason: "stable absolute cloud auth state directory is required".into(),
    })
}

fn env_abs_path(var: &str) -> Option<PathBuf> {
    let val = std::env::var_os(var)?;
    if val.is_empty() {
        return None;
    }
    let path = PathBuf::from(val);
    path.is_absolute().then_some(path)
}

/// Derive a case-insensitive-FS-safe, collision-resistant state path strictly inside `state_dir`.
pub(crate) fn marker_path_for(state_dir: &Path, vault_namespace: &str) -> PathBuf {
    let digest = Sha256::digest(vault_namespace.as_bytes());
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    state_dir.join(format!("cloud-auth-state-{hex}.json"))
}

#[cfg(unix)]
struct TrustedStateDirHandle(std::fs::File);

#[cfg(not(unix))]
struct TrustedStateDirHandle;

#[cfg(unix)]
fn open_trusted_state_dir(dir: &Path) -> Result<TrustedStateDirHandle, FfiCloudAuthError> {
    open_trusted_state_dir_fd(dir).map(TrustedStateDirHandle)
}

#[cfg(not(unix))]
fn open_trusted_state_dir(dir: &Path) -> Result<TrustedStateDirHandle, FfiCloudAuthError> {
    open_trusted_state_dir_fd(dir)?;
    Ok(TrustedStateDirHandle)
}

#[cfg(unix)]
fn sync_trusted_state_dir(dir: &TrustedStateDirHandle) -> Result<(), FfiCloudAuthError> {
    sync_dir_fd(&dir.0)
}

#[cfg(not(unix))]
fn sync_trusted_state_dir(_dir: &TrustedStateDirHandle) -> Result<(), FfiCloudAuthError> {
    sync_dir_fd(&())
}

/// Ensure the state directory exists, passes trust checks, and can be opened for durable sync
/// BEFORE mutating `SecretStore`.
pub(crate) fn preflight_trusted_state_dir(path: &Path) -> Result<(), FfiCloudAuthError> {
    let parent = require_parent_dir(path)?;
    ensure_trusted_state_dir(parent)?;
    let _dir = open_trusted_state_dir(parent)?;
    Ok(())
}

/// Atomically publish `record` (`0o600` temp file + `sync_all` + `rename` + `sync_dir_fd`).
///
/// For `StateRecord::Committed`, if `sync_dir_fd` fails AFTER `rename`, immediately unlinks `path`
/// (zero-byte allocation — succeeds even under `RLIMIT_FSIZE = 0`) so un-synced positive commit
/// evidence cannot authorize a cold restore, and attempts to sync the parent dir after unlink.
pub(crate) fn publish_state_record(
    path: &Path,
    vault_namespace: &str,
    record: &StateRecord,
) -> Result<(), FfiCloudAuthError> {
    let parent = require_parent_dir(path)?;
    ensure_trusted_state_dir(parent)?;
    let parent_dir = open_trusted_state_dir(parent)?;
    write_record_atomic_rename(parent, path, vault_namespace, record)?;
    if let Err(sync_err) = sync_trusted_state_dir(&parent_dir) {
        if matches!(record, StateRecord::Committed { .. }) {
            // Destroy un-synced positive commit evidence without allocating any disk blocks.
            match std::fs::remove_file(path) {
                Ok(()) => {
                    if sync_trusted_state_dir(&parent_dir).is_err() {
                        return Err(FfiCloudAuthError::SecretStoreFailed {
                            reason: "failed to durably sync revocation of unsynced commit record"
                                .into(),
                        });
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => {
                    return Err(FfiCloudAuthError::SecretStoreFailed {
                        reason: "failed to revoke unsynced commit record".into(),
                    });
                }
            }
        }
        return Err(sync_err);
    }
    Ok(())
}

/// Zero-allocation fallback used during teardown when writing `PendingWipe` fails (e.g. disk full
/// or `RLIMIT_FSIZE = 0`): unlinks any existing `Committed` record so persisted credentials lose
/// positive commit evidence and cannot be restored after restart.
pub(crate) fn revoke_commit_record_without_alloc(
    path: &Path,
    expected_namespace: &str,
) -> Result<(), FfiCloudAuthError> {
    let parent = require_parent_dir(path)?;
    if !check_dir_trust_if_exists(parent)? {
        return Ok(());
    }
    let parent_dir = open_trusted_state_dir(parent)?;
    if !matches!(
        read_record_file_only(path, expected_namespace)?,
        Some(StateRecord::Committed { .. })
    ) {
        return Ok(());
    }
    match std::fs::remove_file(path) {
        Ok(()) => {
            sync_trusted_state_dir(&parent_dir).map_err(|_| FfiCloudAuthError::SecretStoreFailed {
                reason: "failed to durably sync commit record revocation".into(),
            })
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(FfiCloudAuthError::SecretStoreFailed {
            reason: "failed to revoke committed state record".into(),
        }),
    }
}

/// Safely read and verify a per-namespace state record (`regular file`, bounded read, owner match).
///
/// Validates parent directory trust BEFORE inspecting the file, including when no file exists.
pub(crate) fn read_state_record(
    path: &Path,
    expected_namespace: &str,
) -> Result<Option<StateRecord>, FfiCloudAuthError> {
    let parent = require_parent_dir(path)?;
    if !check_dir_trust_if_exists(parent)? {
        return Ok(None);
    }
    read_record_file_only(path, expected_namespace)
}

/// Verify directory trust, open parent fd, verify ownership, unlink, and sync parent directory.
pub(crate) fn clear_state_record(
    path: &Path,
    expected_namespace: &str,
) -> Result<(), FfiCloudAuthError> {
    let parent = require_parent_dir(path)?;
    if !check_dir_trust_if_exists(parent)? {
        return Ok(());
    }
    let parent_dir = open_trusted_state_dir(parent)?;
    if read_record_file_only(path, expected_namespace)?.is_none() {
        return Ok(());
    }
    match std::fs::remove_file(path) {
        Ok(()) => sync_trusted_state_dir(&parent_dir),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(FfiCloudAuthError::SecretStoreFailed {
            reason: "failed to remove cloud auth state record".into(),
        }),
    }
}

fn write_record_atomic_rename(
    parent: &Path,
    path: &Path,
    vault_namespace: &str,
    record: &StateRecord,
) -> Result<(), FfiCloudAuthError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if !meta.file_type().is_file() => {
            return Err(FfiCloudAuthError::SecretStoreFailed {
                reason: "cloud auth state record path is not a regular file".into(),
            });
        }
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => {
            return Err(FfiCloudAuthError::SecretStoreFailed {
                reason: "failed to inspect cloud auth state record".into(),
            });
        }
    }

    let persisted = match record {
        StateRecord::Committed { commit_id } => PersistedStateRecord {
            v: RECORD_VERSION,
            vault_namespace: vault_namespace.to_owned(),
            state: PersistedStateTag::Committed,
            commit_id: Some(commit_id.clone()),
            revoked: false,
        },
        StateRecord::PendingWipe { revoked } => PersistedStateRecord {
            v: RECORD_VERSION,
            vault_namespace: vault_namespace.to_owned(),
            state: PersistedStateTag::PendingWipe,
            commit_id: None,
            revoked: *revoked,
        },
    };
    let payload =
        serde_json::to_vec(&persisted).map_err(|_| FfiCloudAuthError::SecretStoreFailed {
            reason: "failed to encode cloud auth state record".into(),
        })?;

    let tmp_path = parent.join(random_temp_filename()?);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }

    let write_res = (|| -> Result<(), FfiCloudAuthError> {
        #[cfg(test)]
        if FAIL_RECORD_WRITES.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(FfiCloudAuthError::SecretStoreFailed {
                reason: "injected state record write failure".into(),
            });
        }
        let mut file = opts
            .open(&tmp_path)
            .map_err(|_| FfiCloudAuthError::SecretStoreFailed {
                reason: "failed to create temporary cloud auth state record".into(),
            })?;
        file.write_all(&payload)
            .and_then(|()| file.sync_all())
            .map_err(|_| FfiCloudAuthError::SecretStoreFailed {
                reason: "failed to flush cloud auth state record".into(),
            })?;
        drop(file);
        std::fs::rename(&tmp_path, path).map_err(|_| FfiCloudAuthError::SecretStoreFailed {
            reason: "failed to publish cloud auth state record".into(),
        })?;
        Ok(())
    })();

    if write_res.is_err() {
        let _ = std::fs::remove_file(&tmp_path);
    }
    write_res
}

fn read_record_file_only(
    path: &Path,
    expected_namespace: &str,
) -> Result<Option<StateRecord>, FfiCloudAuthError> {
    let Some(file) = open_regular_readonly(path)? else {
        return Ok(None);
    };
    let mut buf = Vec::with_capacity(256);
    file.take((MAX_RECORD_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|_| FfiCloudAuthError::SecretStoreFailed {
            reason: "failed to read cloud auth state record".into(),
        })?;
    if buf.len() > MAX_RECORD_BYTES {
        return Err(FfiCloudAuthError::SecretStoreFailed {
            reason: "cloud auth state record exceeds maximum size".into(),
        });
    }
    let parsed: PersistedStateRecord =
        serde_json::from_slice(&buf).map_err(|_| FfiCloudAuthError::SecretStoreFailed {
            reason: "cloud auth state record is malformed".into(),
        })?;
    if parsed.v != RECORD_VERSION || parsed.vault_namespace != expected_namespace {
        return Err(FfiCloudAuthError::SecretStoreFailed {
            reason: "cloud auth state record ownership or version mismatch".into(),
        });
    }
    match parsed.state {
        PersistedStateTag::Committed => {
            let Some(commit_id) = parsed.commit_id.filter(|s| {
                !s.is_empty() && s.len() <= 128 && s.bytes().all(|b| b.is_ascii_hexdigit())
            }) else {
                return Err(FfiCloudAuthError::SecretStoreFailed {
                    reason: "cloud auth committed state record missing valid commit id".into(),
                });
            };
            Ok(Some(StateRecord::Committed { commit_id }))
        }
        PersistedStateTag::PendingWipe => Ok(Some(StateRecord::PendingWipe {
            revoked: parsed.revoked,
        })),
    }
}
