//! No-follow file opening, staging, backups and stale `.old` binary cleanup.

use super::*;

pub(super) fn open_regular_readonly_nofollow(path: &Path) -> Result<File, UpdaterError> {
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
pub(super) const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
/// FILE_ATTRIBUTE_REPARSE_POINT (winnt.h).
#[cfg(windows)]
pub(super) const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

pub(super) fn create_private_new_file(path: &Path) -> Result<File, UpdaterError> {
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

pub(super) fn stage_candidate_file(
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

pub(super) fn create_backup_file(
    target_path: &Path,
    backup_path: &Path,
) -> Result<(), UpdaterError> {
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
pub(super) const MAX_METADATA_FILE_BYTES: u64 = 64 * 1024;

/// Default filename of the owner-only trusted release signing keyring inside `<data_dir>`.
pub const TRUSTED_KEYRING_FILE_NAME: &str = "release-keyring.json";

/// Dev/test-only environment opt-in (`=1`) that allows overriding the pinned trusted keyring with
/// inline `--public-key` or an arbitrary `--keyring` path. Refused by default in production.
pub const ALLOW_UNTRUSTED_UPDATE_KEYS_ENV: &str = "GOAT2_ALLOW_UNTRUSTED_UPDATE_KEYS";

pub(super) static FALLBACK_OLD_NONCE: AtomicU64 = AtomicU64::new(1);

pub(super) fn is_locked_file_error(err: &std::io::Error) -> bool {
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

pub(super) fn split_target_parent_and_name(
    target_path: &Path,
) -> Result<(&Path, &str), UpdaterError> {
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

pub(super) fn unique_fallback_old_path(to: &Path) -> std::io::Result<PathBuf> {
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

pub(super) fn try_remove_stale_old_file(path: &Path) -> Result<bool, UpdaterError> {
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

pub(super) fn replace_file_atomically(from: &Path, to: &Path) -> std::io::Result<()> {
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
