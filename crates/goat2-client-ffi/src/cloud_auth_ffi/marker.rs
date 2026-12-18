//! Durable, namespace-isolated, non-secret transaction & pending-wipe marker management (`M1-B`).
//!
//! Security properties:
//! - Requires a stable, absolute, app-private state directory; fails closed when unavailable
//!   (never falls back to ephemeral `TMPDIR` / `temp_dir()`).
//! - Derives a unique, case-insensitive-FS-safe filename per `vault_namespace` via full SHA-256 hex
//!   digest, and embeds + verifies `vaultNamespace` inside the marker payload on every read/remove.
//! - Rejects symlinks, directories, FIFOs, sockets, and oversized files; uses `O_NOFOLLOW` where
//!   defined plus post-open `fstat` regular-file + `(dev, ino)` verification, bounded reads, atomic
//!   `O_CREAT | O_EXCL` (`0o600`) temp-file writes with `sync_all`, rename, and parent dir `fsync`.

use crate::cloud_auth_ffi::FfiCloudAuthError;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

const MARKER_VERSION: u32 = 1;
const MAX_MARKER_BYTES: usize = 4096;

/// Durable transaction state persisted in the per-namespace state marker file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StateMarkerKind {
    /// A sign-out (`revoked = false`) or revocation (`revoked = true`) wipe is in progress or failed.
    PendingWipe { revoked: bool },
    /// A `sign_in` write is in flight or failed finalization/rollback.
    PendingSignIn,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedStateMarker {
    v: u32,
    vault_namespace: String,
    kind: PersistedKind,
    #[serde(default)]
    revoked: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum PersistedKind {
    PendingWipe,
    PendingSignIn,
}

/// Resolve a stable, absolute, app-private state directory.
///
/// Fails closed if `explicit` is invalid/relative or if `None` and no stable absolute directory
/// environment variable (`GOAT_CLOUD_AUTH_STATE_DIR`, `XDG_STATE_HOME`, `HOME`, `LOCALAPPDATA`)
/// is configured. Never falls back to temporary directories.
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

/// Derive a case-insensitive-FS-safe, collision-resistant marker path strictly inside `state_dir`.
pub(crate) fn marker_path_for(state_dir: &Path, vault_namespace: &str) -> PathBuf {
    let digest = Sha256::digest(vault_namespace.as_bytes());
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    state_dir.join(format!("cloud-auth-state-{hex}.json"))
}

/// Atomically persist a durable state marker with `0o600` permissions, `sync_all`, rename, and
/// parent directory `fsync`.
pub(crate) fn write_state_marker(
    path: &Path,
    vault_namespace: &str,
    kind: StateMarkerKind,
) -> Result<(), FfiCloudAuthError> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| FfiCloudAuthError::InvalidInput {
            reason: "cloud auth state marker must have a parent directory".into(),
        })?;
    ensure_trusted_state_dir(parent)?;

    // Reject replacing any existing non-regular entry (directory, symlink, FIFO, socket, device).
    match std::fs::symlink_metadata(path) {
        Ok(meta) if !meta.file_type().is_file() => {
            return Err(FfiCloudAuthError::SecretStoreFailed {
                reason: "cloud auth state marker path is not a regular file".into(),
            });
        }
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => {
            return Err(FfiCloudAuthError::SecretStoreFailed {
                reason: "failed to inspect cloud auth state marker".into(),
            });
        }
    }

    let (persisted_kind, revoked) = match kind {
        StateMarkerKind::PendingWipe { revoked } => (PersistedKind::PendingWipe, revoked),
        StateMarkerKind::PendingSignIn => (PersistedKind::PendingSignIn, false),
    };
    let payload = serde_json::to_vec(&PersistedStateMarker {
        v: MARKER_VERSION,
        vault_namespace: vault_namespace.to_owned(),
        kind: persisted_kind,
        revoked,
    })
    .map_err(|_| FfiCloudAuthError::SecretStoreFailed {
        reason: "failed to encode cloud auth state marker".into(),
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
        let mut file = opts
            .open(&tmp_path)
            .map_err(|_| FfiCloudAuthError::SecretStoreFailed {
                reason: "failed to create temporary cloud auth state marker".into(),
            })?;
        file.write_all(&payload)
            .and_then(|()| file.sync_all())
            .map_err(|_| FfiCloudAuthError::SecretStoreFailed {
                reason: "failed to flush cloud auth state marker".into(),
            })?;
        drop(file);
        std::fs::rename(&tmp_path, path).map_err(|_| FfiCloudAuthError::SecretStoreFailed {
            reason: "failed to publish cloud auth state marker".into(),
        })?;
        sync_parent_dir(parent)?;
        Ok(())
    })();

    if write_res.is_err() {
        let _ = std::fs::remove_file(&tmp_path);
    }
    write_res
}

/// Safely read and verify a per-namespace state marker (`regular file`, bounded read, owner match).
pub(crate) fn read_state_marker(
    path: &Path,
    expected_namespace: &str,
) -> Result<Option<StateMarkerKind>, FfiCloudAuthError> {
    let Some(file) = open_regular_readonly(path)? else {
        return Ok(None);
    };
    let mut buf = Vec::with_capacity(256);
    file.take((MAX_MARKER_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|_| FfiCloudAuthError::SecretStoreFailed {
            reason: "failed to read cloud auth state marker".into(),
        })?;
    if buf.len() > MAX_MARKER_BYTES {
        return Err(FfiCloudAuthError::SecretStoreFailed {
            reason: "cloud auth state marker exceeds maximum size".into(),
        });
    }
    let parsed: PersistedStateMarker =
        serde_json::from_slice(&buf).map_err(|_| FfiCloudAuthError::SecretStoreFailed {
            reason: "cloud auth state marker is malformed".into(),
        })?;
    if parsed.v != MARKER_VERSION || parsed.vault_namespace != expected_namespace {
        return Err(FfiCloudAuthError::SecretStoreFailed {
            reason: "cloud auth state marker ownership or version mismatch".into(),
        });
    }
    Ok(Some(match parsed.kind {
        PersistedKind::PendingWipe => StateMarkerKind::PendingWipe {
            revoked: parsed.revoked,
        },
        PersistedKind::PendingSignIn => StateMarkerKind::PendingSignIn,
    }))
}

/// Verify ownership and durably remove the per-namespace state marker, syncing its parent directory.
pub(crate) fn clear_state_marker(
    path: &Path,
    expected_namespace: &str,
) -> Result<(), FfiCloudAuthError> {
    if read_state_marker(path, expected_namespace)?.is_none() {
        return Ok(());
    }
    match std::fs::remove_file(path) {
        Ok(()) => {
            if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
                sync_parent_dir(parent)?;
            }
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(FfiCloudAuthError::SecretStoreFailed {
            reason: "failed to remove cloud auth state marker".into(),
        }),
    }
}

fn ensure_trusted_state_dir(dir: &Path) -> Result<(), FfiCloudAuthError> {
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
            reason: "failed to prepare cloud auth state directory".into(),
        })?;
    let meta =
        std::fs::symlink_metadata(dir).map_err(|_| FfiCloudAuthError::SecretStoreFailed {
            reason: "failed to inspect cloud auth state directory".into(),
        })?;
    if !meta.file_type().is_dir() {
        return Err(FfiCloudAuthError::SecretStoreFailed {
            reason: "cloud auth state directory must be a real directory".into(),
        });
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if (meta.permissions().mode() & 0o002) != 0 {
            return Err(FfiCloudAuthError::SecretStoreFailed {
                reason: "cloud auth state directory must not be world-writable".into(),
            });
        }
    }
    Ok(())
}

fn open_regular_readonly(path: &Path) -> Result<Option<std::fs::File>, FfiCloudAuthError> {
    let lstat_meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => {
            return Err(FfiCloudAuthError::SecretStoreFailed {
                reason: "failed to inspect cloud auth state marker".into(),
            });
        }
    };
    if !lstat_meta.file_type().is_file() {
        return Err(FfiCloudAuthError::SecretStoreFailed {
            reason: "cloud auth state marker path is not a regular file".into(),
        });
    }

    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    apply_o_nofollow(&mut opts);

    let file = match opts.open(path) {
        Ok(f) => f,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => {
            return Err(FfiCloudAuthError::SecretStoreFailed {
                reason: "failed to open cloud auth state marker".into(),
            });
        }
    };
    let fd_meta = file
        .metadata()
        .map_err(|_| FfiCloudAuthError::SecretStoreFailed {
            reason: "failed to inspect opened cloud auth state marker".into(),
        })?;
    if !fd_meta.file_type().is_file() || fd_meta.len() > MAX_MARKER_BYTES as u64 {
        return Err(FfiCloudAuthError::SecretStoreFailed {
            reason: "cloud auth state marker is invalid or oversized".into(),
        });
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if fd_meta.dev() != lstat_meta.dev() || fd_meta.ino() != lstat_meta.ino() {
            return Err(FfiCloudAuthError::SecretStoreFailed {
                reason: "cloud auth state marker changed during open".into(),
            });
        }
    }
    Ok(Some(file))
}

#[cfg(unix)]
fn apply_o_nofollow(opts: &mut std::fs::OpenOptions) {
    use std::os::unix::fs::OpenOptionsExt;
    // O_NOFOLLOW | O_NONBLOCK prevents symlink following and blocking on special files (FIFOs).
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        target_arch = "x86_64"
    ))]
    opts.custom_flags(0x20800);
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        target_arch = "aarch64"
    ))]
    opts.custom_flags(0x10800);
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    opts.custom_flags(0x0104);
    let _ = opts;
}

fn sync_parent_dir(dir: &Path) -> Result<(), FfiCloudAuthError> {
    #[cfg(unix)]
    {
        let dir_file =
            std::fs::File::open(dir).map_err(|_| FfiCloudAuthError::SecretStoreFailed {
                reason: "failed to open cloud auth state directory for sync".into(),
            })?;
        dir_file
            .sync_all()
            .map_err(|_| FfiCloudAuthError::SecretStoreFailed {
                reason: "failed to sync cloud auth state directory".into(),
            })?;
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
    }
    Ok(())
}

fn random_temp_filename() -> Result<String, FfiCloudAuthError> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| FfiCloudAuthError::SecretStoreFailed {
        reason: "OS CSPRNG unavailable for state marker write".into(),
    })?;
    let mut hex = String::with_capacity(32);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    Ok(format!(".cloud-auth-tmp-{hex}"))
}
