//! Durable non-secret pending-wipe marker management for `CloudAuthManagerHandle` (`M1-B`).
//!
//! Ensures failed sign-out/revocation wipes (e.g. while platform Keychain/Keystore is locked)
//! remain durably fail-closed across genuine process restarts, even under default config.

use crate::cloud_auth_ffi::FfiCloudAuthError;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Resolve the durable pending-wipe marker path: uses caller-supplied path when provided, or
/// derives a deterministic app-private per-namespace marker path when `None`.
pub(crate) fn resolve_marker_path(
    explicit: Option<String>,
    vault_namespace: &str,
) -> Result<PathBuf, FfiCloudAuthError> {
    if let Some(path) = explicit {
        if path.is_empty() || path.chars().any(|c| c.is_control()) {
            return Err(FfiCloudAuthError::InvalidInput {
                reason: "invalid pending wipe marker path".into(),
            });
        }
        return Ok(PathBuf::from(path));
    }
    Ok(default_marker_path(vault_namespace))
}

/// Deterministic app-private default marker path scoped by `vault_namespace`.
pub(crate) fn default_marker_path(vault_namespace: &str) -> PathBuf {
    let base = std::env::var_os("GOAT_CLOUD_AUTH_STATE_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("XDG_STATE_HOME")
                .filter(|v| !v.is_empty())
                .map(|p| PathBuf::from(p).join("goat2").join("cloud-auth"))
        })
        .or_else(|| {
            std::env::var_os("HOME").filter(|v| !v.is_empty()).map(|p| {
                PathBuf::from(p)
                    .join(".local")
                    .join("state")
                    .join("goat2")
                    .join("cloud-auth")
            })
        })
        .unwrap_or_else(|| std::env::temp_dir().join("goat2-cloud-auth"));
    base.join(format!("pending-wipe-{vault_namespace}.json"))
}

/// Preflight check executed BEFORE `sign_in` mutates `SecretStore`: rejects unusable marker paths
/// (such as a directory or symlink at the marker location, or a regular file blocking its parent).
pub(crate) fn preflight_marker_for_clear(path: &Path) -> Result<(), FfiCloudAuthError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        match std::fs::symlink_metadata(parent) {
            Ok(meta) if !meta.is_dir() => {
                return Err(FfiCloudAuthError::SecretStoreFailed {
                    reason: "pending wipe marker parent is not a directory".into(),
                });
            }
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => {
                return Err(FfiCloudAuthError::SecretStoreFailed {
                    reason: "failed to inspect pending wipe marker parent".into(),
                });
            }
        }
    }
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.is_dir() || meta.file_type().is_symlink() {
                return Err(FfiCloudAuthError::SecretStoreFailed {
                    reason: "pending wipe marker path is not a regular file".into(),
                });
            }
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(FfiCloudAuthError::SecretStoreFailed {
            reason: "failed to inspect pending wipe marker".into(),
        }),
    }
}

/// Persist the non-secret pending-wipe marker with restrictive permissions before `delete_secret`.
pub(crate) fn write_pending_wipe_marker(
    path: &Path,
    revoked: bool,
) -> Result<(), FfiCloudAuthError> {
    let body = if revoked {
        b"{\"v\":1,\"revoked\":true}\n".as_slice()
    } else {
        b"{\"v\":1,\"revoked\":false}\n".as_slice()
    };
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        create_private_dir_all(parent)?;
    }
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() || meta.file_type().is_symlink() => {
            return Err(FfiCloudAuthError::SecretStoreFailed {
                reason: "pending wipe marker path is not a regular file".into(),
            });
        }
        _ => {}
    }

    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts
        .open(path)
        .map_err(|_| FfiCloudAuthError::SecretStoreFailed {
            reason: "failed to persist pending wipe marker".into(),
        })?;
    file.write_all(body)
        .and_then(|()| file.sync_all())
        .map_err(|_| FfiCloudAuthError::SecretStoreFailed {
            reason: "failed to flush pending wipe marker".into(),
        })
}

/// Inspect the durable marker file; returns `Ok(Some(revoked))` if a prior wipe is still pending.
pub(crate) fn read_pending_wipe_marker(path: &Path) -> Result<Option<bool>, FfiCloudAuthError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() || meta.file_type().is_symlink() => {
            return Err(FfiCloudAuthError::SecretStoreFailed {
                reason: "pending wipe marker path is invalid".into(),
            });
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => {
            return Err(FfiCloudAuthError::SecretStoreFailed {
                reason: "failed to inspect pending wipe marker".into(),
            });
        }
        Ok(_) => {}
    }
    match std::fs::read_to_string(path) {
        Ok(content) => Ok(Some(content.contains("\"revoked\":true"))),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(FfiCloudAuthError::SecretStoreFailed {
            reason: "failed to read pending wipe marker".into(),
        }),
    }
}

/// Remove the durable pending-wipe marker once credentials have been cleanly wiped or replaced.
pub(crate) fn clear_pending_wipe_marker(path: &Path) -> Result<(), FfiCloudAuthError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() || meta.file_type().is_symlink() => {
            return Err(FfiCloudAuthError::SecretStoreFailed {
                reason: "pending wipe marker path is not a regular file".into(),
            });
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => {
            return Err(FfiCloudAuthError::SecretStoreFailed {
                reason: "failed to inspect pending wipe marker".into(),
            });
        }
        Ok(_) => {}
    }
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(FfiCloudAuthError::SecretStoreFailed {
            reason: "failed to clear pending wipe marker".into(),
        }),
    }
}

fn create_private_dir_all(dir: &Path) -> Result<(), FfiCloudAuthError> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .create(dir)
        .map_err(|_| FfiCloudAuthError::SecretStoreFailed {
            reason: "failed to prepare pending wipe marker directory".into(),
        })
}
