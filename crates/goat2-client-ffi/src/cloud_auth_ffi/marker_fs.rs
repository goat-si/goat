//! Low-level OS filesystem trust, `O_NOFOLLOW | O_NONBLOCK` open, and directory `fsync` helpers
//! for [`super::marker`] (`M1-B`).

use crate::cloud_auth_ffi::FfiCloudAuthError;
use std::path::Path;

pub(super) const MAX_RECORD_BYTES: usize = 4096;

#[cfg(test)]
pub(crate) static FAIL_NEXT_DIR_SYNC: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

pub(super) fn require_parent_dir(path: &Path) -> Result<&Path, FfiCloudAuthError> {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| FfiCloudAuthError::InvalidInput {
            reason: "cloud auth state record must have a parent directory".into(),
        })
}

pub(super) fn validate_dir_metadata(meta: &std::fs::Metadata) -> Result<(), FfiCloudAuthError> {
    if !meta.file_type().is_dir() {
        return Err(FfiCloudAuthError::SecretStoreFailed {
            reason: "cloud auth state directory must be a real directory".into(),
        });
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if (meta.permissions().mode() & 0o022) != 0 {
            return Err(FfiCloudAuthError::SecretStoreFailed {
                reason: "cloud auth state directory permissions are too permissive".into(),
            });
        }
    }
    Ok(())
}

pub(super) fn check_dir_trust_if_exists(dir: &Path) -> Result<bool, FfiCloudAuthError> {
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

pub(super) fn ensure_trusted_state_dir(dir: &Path) -> Result<(), FfiCloudAuthError> {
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
pub(super) fn open_trusted_state_dir_fd(dir: &Path) -> Result<std::fs::File, FfiCloudAuthError> {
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
pub(super) fn open_trusted_state_dir_fd(dir: &Path) -> Result<(), FfiCloudAuthError> {
    let meta =
        std::fs::symlink_metadata(dir).map_err(|_| FfiCloudAuthError::SecretStoreFailed {
            reason: "failed to inspect cloud auth state directory".into(),
        })?;
    validate_dir_metadata(&meta)
}

#[cfg(unix)]
pub(super) fn sync_dir_fd(dir_fd: &std::fs::File) -> Result<(), FfiCloudAuthError> {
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
pub(super) fn sync_dir_fd(_dir_fd: &()) -> Result<(), FfiCloudAuthError> {
    #[cfg(test)]
    if FAIL_NEXT_DIR_SYNC.swap(false, std::sync::atomic::Ordering::SeqCst) {
        return Err(FfiCloudAuthError::SecretStoreFailed {
            reason: "injected cloud auth state directory sync failure".into(),
        });
    }
    Ok(())
}

pub(super) fn open_regular_readonly(
    path: &Path,
) -> Result<Option<std::fs::File>, FfiCloudAuthError> {
    let lstat_meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => {
            return Err(FfiCloudAuthError::SecretStoreFailed {
                reason: "failed to inspect cloud auth state record".into(),
            });
        }
    };
    if !lstat_meta.file_type().is_file() {
        return Err(FfiCloudAuthError::SecretStoreFailed {
            reason: "cloud auth state record path is not a regular file".into(),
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
                reason: "failed to open cloud auth state record".into(),
            });
        }
    };
    let fd_meta = file
        .metadata()
        .map_err(|_| FfiCloudAuthError::SecretStoreFailed {
            reason: "failed to inspect opened cloud auth state record".into(),
        })?;
    if !fd_meta.file_type().is_file() || fd_meta.len() > MAX_RECORD_BYTES as u64 {
        return Err(FfiCloudAuthError::SecretStoreFailed {
            reason: "cloud auth state record is invalid or oversized".into(),
        });
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if fd_meta.dev() != lstat_meta.dev() || fd_meta.ino() != lstat_meta.ino() {
            return Err(FfiCloudAuthError::SecretStoreFailed {
                reason: "cloud auth state record changed during open".into(),
            });
        }
    }
    Ok(Some(file))
}

/// Platform-exact `O_NOFOLLOW | O_NONBLOCK` flags matching Linux, Android (all 4 ABIs), and Apple.
#[cfg(unix)]
pub(crate) const fn platform_nofollow_nonblock_flags() -> i32 {
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        any(target_arch = "x86_64", target_arch = "x86")
    ))]
    {
        // O_NOFOLLOW (0o400000 = 0x20000) | O_NONBLOCK (0o4000 = 0x800)
        0x20800
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        any(target_arch = "aarch64", target_arch = "arm")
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
            any(
                target_arch = "x86_64",
                target_arch = "x86",
                target_arch = "aarch64",
                target_arch = "arm"
            )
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

pub(super) fn random_temp_filename() -> Result<String, FfiCloudAuthError> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| FfiCloudAuthError::SecretStoreFailed {
        reason: "OS CSPRNG unavailable for state record write".into(),
    })?;
    let mut hex = String::with_capacity(32);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    Ok(format!(".cloud-auth-tmp-{hex}"))
}
