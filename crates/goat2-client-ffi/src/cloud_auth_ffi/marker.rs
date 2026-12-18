//! Durable, namespace-isolated, non-secret transaction & pending-wipe marker management (`M1-B`).
//!
//! Security properties:
//! - Requires a stable, absolute, app-private state directory; fails closed when unavailable
//!   (never falls back to ephemeral `TMPDIR` / `temp_dir()`).
//! - Validates parent directory trust (real non-symlink directory, neither group- nor world-writable,
//!   `mode & 0o022 == 0`) before every read, write, and clear—including when no marker file exists.
//! - Derives a unique, case-insensitive-FS-safe filename per `vault_namespace` via full SHA-256 hex
//!   digest, and embeds + verifies `vaultNamespace` inside the marker payload on every read/remove.
//! - Rejects symlinks, directories, FIFOs, sockets, and oversized files; opens with platform-exact
//!   `O_NOFOLLOW | O_NONBLOCK` plus post-open `fstat` regular-file + `(dev, ino)` verification and
//!   bounded `<= 4096B` reads.
//! - Opens the trusted parent directory fd BEFORE unlinking a marker; if post-unlink `fsync(dir_fd)`
//!   fails, immediately re-establishes the marker file on disk before returning an error so durable
//!   recovery evidence is never lost when rollback also fails.

use crate::cloud_auth_ffi::FfiCloudAuthError;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

const MARKER_VERSION: u32 = 1;
const MAX_MARKER_BYTES: usize = 4096;

#[cfg(test)]
pub(crate) static FAIL_NEXT_DIR_SYNC: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Durable pending transaction state persisted in the per-namespace state marker file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StateMarkerKind {
    /// A sign-out (`revoked = false`) or revocation (`revoked = true`) wipe is in progress or failed.
    Wipe { revoked: bool },
    /// A `sign_in` write is in flight or failed finalization/rollback.
    SignIn,
    /// A `commit_refresh` rotation write is in flight or failed finalization/rollback.
    Refresh,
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
enum PersistedKind {
    #[serde(rename = "pending_wipe")]
    Wipe,
    #[serde(rename = "pending_sign_in")]
    SignIn,
    #[serde(rename = "pending_refresh")]
    Refresh,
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
    let parent = require_parent_dir(path)?;
    ensure_trusted_state_dir(parent)?;
    let parent_fd = open_trusted_state_dir_fd(parent)?;
    write_marker_atomic_rename(parent, path, vault_namespace, kind)?;
    sync_dir_fd(&parent_fd)
}

/// Safely read and verify a per-namespace state marker (`regular file`, bounded read, owner match).
///
/// Validates parent directory trust BEFORE inspecting the marker file, including when missing.
pub(crate) fn read_state_marker(
    path: &Path,
    expected_namespace: &str,
) -> Result<Option<StateMarkerKind>, FfiCloudAuthError> {
    let parent = require_parent_dir(path)?;
    if !check_dir_trust_if_exists(parent)? {
        return Ok(None);
    }
    read_marker_file_only(path, expected_namespace)
}

/// Verify directory trust + open parent dir fd + verify marker ownership BEFORE unlinking.
///
/// If `fsync(parent_fd)` fails AFTER unlink succeeded, immediately re-establishes the marker file
/// on disk before returning `Err` so durable recovery evidence is never absent during rollback.
pub(crate) fn clear_state_marker(
    path: &Path,
    expected_namespace: &str,
) -> Result<(), FfiCloudAuthError> {
    let parent = require_parent_dir(path)?;
    if !check_dir_trust_if_exists(parent)? {
        return Ok(());
    }
    // Open & validate parent directory fd BEFORE any unlink mutation (blocks 0o300/0o000/0o777).
    let parent_fd = open_trusted_state_dir_fd(parent)?;
    let Some(existing_kind) = read_marker_file_only(path, expected_namespace)? else {
        return Ok(());
    };
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => {
            return Err(FfiCloudAuthError::SecretStoreFailed {
                reason: "failed to remove cloud auth state marker".into(),
            });
        }
    }
    if let Err(sync_err) = sync_dir_fd(&parent_fd) {
        // Post-unlink sync failure: re-establish durable recovery evidence on disk before rollback.
        let _ = write_marker_atomic_rename(parent, path, expected_namespace, existing_kind);
        return Err(sync_err);
    }
    Ok(())
}

fn write_marker_atomic_rename(
    parent: &Path,
    path: &Path,
    vault_namespace: &str,
    kind: StateMarkerKind,
) -> Result<(), FfiCloudAuthError> {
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
        StateMarkerKind::Wipe { revoked } => (PersistedKind::Wipe, revoked),
        StateMarkerKind::SignIn => (PersistedKind::SignIn, false),
        StateMarkerKind::Refresh => (PersistedKind::Refresh, false),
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
        Ok(())
    })();

    if write_res.is_err() {
        let _ = std::fs::remove_file(&tmp_path);
    }
    write_res
}

fn read_marker_file_only(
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
        PersistedKind::Wipe => StateMarkerKind::Wipe {
            revoked: parsed.revoked,
        },
        PersistedKind::SignIn => StateMarkerKind::SignIn,
        PersistedKind::Refresh => StateMarkerKind::Refresh,
    }))
}

fn require_parent_dir(path: &Path) -> Result<&Path, FfiCloudAuthError> {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| FfiCloudAuthError::InvalidInput {
            reason: "cloud auth state marker must have a parent directory".into(),
        })
}

fn validate_dir_metadata(meta: &std::fs::Metadata) -> Result<(), FfiCloudAuthError> {
    if !meta.file_type().is_dir() {
        return Err(FfiCloudAuthError::SecretStoreFailed {
            reason: "cloud auth state directory must be a real directory".into(),
        });
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Reject group-writable (0o020) and world-writable (0o002) state directories.
        if (meta.permissions().mode() & 0o022) != 0 {
            return Err(FfiCloudAuthError::SecretStoreFailed {
                reason: "cloud auth state directory permissions are too permissive".into(),
            });
        }
    }
    Ok(())
}

fn check_dir_trust_if_exists(dir: &Path) -> Result<bool, FfiCloudAuthError> {
    match std::fs::symlink_metadata(dir) {
        Ok(meta) => {
            validate_dir_metadata(&meta)?;
            Ok(true)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(FfiCloudAuthError::SecretStoreFailed {
            reason: "failed to inspect cloud auth state directory".into(),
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
    validate_dir_metadata(&meta)
}

#[cfg(unix)]
fn open_trusted_state_dir_fd(dir: &Path) -> Result<std::fs::File, FfiCloudAuthError> {
    use std::os::unix::fs::MetadataExt;
    let lstat_meta =
        std::fs::symlink_metadata(dir).map_err(|_| FfiCloudAuthError::SecretStoreFailed {
            reason: "failed to inspect cloud auth state directory".into(),
        })?;
    validate_dir_metadata(&lstat_meta)?;

    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    apply_o_nofollow_nonblock(&mut opts);
    let dir_file = opts
        .open(dir)
        .map_err(|_| FfiCloudAuthError::SecretStoreFailed {
            reason: "failed to open cloud auth state directory".into(),
        })?;
    let fd_meta = dir_file
        .metadata()
        .map_err(|_| FfiCloudAuthError::SecretStoreFailed {
            reason: "failed to inspect opened cloud auth state directory".into(),
        })?;
    validate_dir_metadata(&fd_meta)?;
    if fd_meta.dev() != lstat_meta.dev() || fd_meta.ino() != lstat_meta.ino() {
        return Err(FfiCloudAuthError::SecretStoreFailed {
            reason: "cloud auth state directory changed during open".into(),
        });
    }
    Ok(dir_file)
}

#[cfg(not(unix))]
fn open_trusted_state_dir_fd(dir: &Path) -> Result<(), FfiCloudAuthError> {
    let meta =
        std::fs::symlink_metadata(dir).map_err(|_| FfiCloudAuthError::SecretStoreFailed {
            reason: "failed to inspect cloud auth state directory".into(),
        })?;
    validate_dir_metadata(&meta)
}

#[cfg(unix)]
fn sync_dir_fd(dir_fd: &std::fs::File) -> Result<(), FfiCloudAuthError> {
    #[cfg(test)]
    if FAIL_NEXT_DIR_SYNC.swap(false, std::sync::atomic::Ordering::SeqCst) {
        return Err(FfiCloudAuthError::SecretStoreFailed {
            reason: "injected cloud auth state directory sync failure".into(),
        });
    }
    dir_fd
        .sync_all()
        .map_err(|_| FfiCloudAuthError::SecretStoreFailed {
            reason: "failed to sync cloud auth state directory".into(),
        })
}

#[cfg(not(unix))]
fn sync_dir_fd(_dir_fd: &()) -> Result<(), FfiCloudAuthError> {
    #[cfg(test)]
    if FAIL_NEXT_DIR_SYNC.swap(false, std::sync::atomic::Ordering::SeqCst) {
        return Err(FfiCloudAuthError::SecretStoreFailed {
            reason: "injected cloud auth state directory sync failure".into(),
        });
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
    apply_o_nofollow_nonblock(&mut opts);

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

/// Platform-exact `O_NOFOLLOW | O_NONBLOCK` flags matching Linux/Android/Apple ABIs.
#[cfg(unix)]
pub(crate) const fn platform_nofollow_nonblock_flags() -> i32 {
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        target_arch = "x86_64"
    ))]
    {
        // O_NOFOLLOW (0o400000 = 0x20000) | O_NONBLOCK (0o4000 = 0x800)
        0x20800
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        target_arch = "aarch64"
    ))]
    {
        // O_NOFOLLOW (0o100000 = 0x8000) | O_NONBLOCK (0o4000 = 0x800)
        0x8800
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        // O_NOFOLLOW (0x0100) | O_NONBLOCK (0x0004)
        0x0104
    }
    #[cfg(not(any(
        all(
            any(target_os = "linux", target_os = "android"),
            any(target_arch = "x86_64", target_arch = "aarch64")
        ),
        any(target_os = "macos", target_os = "ios")
    )))]
    {
        0
    }
}

#[cfg(unix)]
fn apply_o_nofollow_nonblock(opts: &mut std::fs::OpenOptions) {
    use std::os::unix::fs::OpenOptionsExt;
    let flags = platform_nofollow_nonblock_flags();
    if flags != 0 {
        opts.custom_flags(flags);
    }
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
