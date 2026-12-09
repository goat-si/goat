//! Owner-only folders and files, thread blob files and asset content types.

use super::*;

/// Set owner-only Unix permissions (`mode`, e.g. `0o700` for dirs or `0o600` for files).
/// No-op on non-Unix platforms.
#[cfg(unix)]
pub(crate) fn set_owner_only_mode(path: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
pub(crate) fn set_owner_only_mode(_path: &Path, _mode: u32) -> std::io::Result<()> {
    Ok(())
}

/// Create `dir` with `0o700` permissions on Unix, or verify an existing entry is a real directory
/// (never a symlink) and tighten it to `0o700`. Returns `Ok(true)` when newly created.
pub(crate) fn create_owner_only_dir(dir: &Path) -> std::io::Result<bool> {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    match builder.create(dir) {
        Ok(()) => {
            set_owner_only_mode(dir, 0o700)?;
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            if !std::fs::symlink_metadata(dir)?.is_dir() {
                return Err(std::io::Error::other("path is not a folder"));
            }
            set_owner_only_mode(dir, 0o700)?;
            Ok(false)
        }
        Err(e) => Err(e),
    }
}

/// Create a brand-new regular file (`create_new`) with `0o600` permissions on Unix (`OpenOptionsExt::mode`
/// + `File::set_permissions` on the opened descriptor).
pub(crate) fn create_owner_only_file(path: &Path) -> std::io::Result<std::fs::File> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let file = opts.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(file)
}

/// Best-effort tightening of an existing real directory (never a symlink) to `0o700` on Unix.
pub(crate) fn tighten_existing_dir(dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::symlink_metadata(dir)
            && meta.is_dir()
            && (meta.permissions().mode() & 0o777) != 0o700
            && let Err(e) = set_owner_only_mode(dir, 0o700)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(
                target: "goat2_host_assets::assets",
                error = ?e.kind(),
                "asset directory could not be made owner-only"
            );
        }
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
    }
}

/// Best-effort tightening of an existing regular file (never a symlink) to `0o600` on Unix.
pub(crate) fn tighten_existing_file(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::symlink_metadata(path)
            && meta.is_file()
            && (meta.permissions().mode() & 0o777) != 0o600
            && let Err(e) = set_owner_only_mode(path, 0o600)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(
                target: "goat2_host_assets::assets",
                error = ?e.kind(),
                "asset file could not be made owner-only"
            );
        }
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

/// Best-effort tightening of an already-opened regular file descriptor to `0o600` on Unix.
pub(super) fn tighten_open_file(file: &std::fs::File) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = file.metadata()
            && meta.is_file()
            && (meta.permissions().mode() & 0o777) != 0o600
            && let Err(e) = file.set_permissions(std::fs::Permissions::from_mode(0o600))
        {
            tracing::warn!(
                target: "goat2_host_assets::assets",
                error = ?e.kind(),
                "opened asset blob could not be made owner-only"
            );
        }
    }
    #[cfg(not(unix))]
    {
        let _ = file;
    }
}

/// Write a new file `name` under `<thread_dir>/blobs/`: the folder must be a real folder (made when
/// missing), the file is created new (never replacing one), written and synced. Call it only under
/// the thread's write gate ([AssetService::gated]).
pub(super) fn write_new_blob(
    thread_dir: &Path,
    name: &str,
    bytes: &[u8],
) -> Result<BlobRef, AssetError> {
    let blobs_dir = thread_dir.join("blobs");
    create_owner_only_dir(&blobs_dir).map_err(|_| AssetError::Storage)?;
    let dest_path = blobs_dir.join(name);
    let mut file = create_owner_only_file(&dest_path).map_err(|_| AssetError::Storage)?;
    let written = (|| -> std::io::Result<()> {
        use std::io::Write;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    drop(file);
    if written.is_err() {
        let _ = std::fs::remove_file(&dest_path);
        return Err(AssetError::Storage);
    }
    Ok(BlobRef {
        path: format!("blobs/{name}"),
        size_bytes: bytes.len() as u64,
    })
}

pub(super) fn extension_for(mime: &str) -> &'static str {
    match normalize_thread_blob_mime(mime) {
        Some("image/png") => "png",
        Some("image/jpeg") => "jpg",
        Some("image/gif") => "gif",
        Some("image/webp") => "webp",
        Some("image/avif") => "avif",
        Some("image/bmp") => "bmp",
        Some("image/x-icon") => "ico",
        Some("image/heic") => "heic",
        Some("image/heif") => "heif",
        Some("image/tiff") => "tiff",
        Some("image/apng") => "apng",
        Some("video/mp4") => "mp4",
        Some("video/webm") => "webm",
        Some("video/quicktime") => "mov",
        Some("video/ogg") => "ogv",
        Some("video/x-matroska") => "mkv",
        Some("video/x-msvideo") => "avi",
        Some("audio/mpeg") => "mp3",
        Some("audio/wav") => "wav",
        Some("audio/ogg") => "ogg",
        Some("audio/mp4") => "m4a",
        Some("audio/webm") => "weba",
        Some("audio/flac") => "flac",
        Some("audio/aac") => "aac",
        Some("audio/opus") => "opus",
        Some("text/html") => "html",
        _ => "bin",
    }
}

/// v1 hostPreviewMimeTypeFromExtension + INLINE_PREVIEW_MIME_TYPES (AssetAccess.ts:84-95) for the
/// file types the Files viewer previews; anything else is a download-safe octet stream.
pub fn content_type_for_path(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" | "jfif" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "svg" => "image/svg+xml",
        "heic" => "image/heic",
        "heif" => "image/heif",
        "tif" | "tiff" => "image/tiff",
        "apng" => "image/apng",
        "pdf" => "application/pdf",
        "html" | "htm" => "text/html",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "ogv" => "video/ogg",
        "mkv" => "video/x-matroska",
        "avi" => "video/x-msvideo",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" | "oga" => "audio/ogg",
        "opus" => "audio/opus",
        "m4a" => "audio/mp4",
        "aac" => "audio/aac",
        "flac" => "audio/flac",
        "weba" => "audio/webm",
        _ => "application/octet-stream",
    }
}

/// Valid single-component blob filename inside `<thread_dir>/blobs/`.
pub(super) fn valid_blob_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

#[cfg(unix)]
pub(super) fn open_blob_no_follow(dir: &Path, name: &str) -> Result<std::fs::File, AssetError> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;

    let c_dir = CString::new(dir.as_os_str().as_bytes()).map_err(|_| AssetError::NotFound)?;
    let c_name = CString::new(name).map_err(|_| AssetError::NotFound)?;
    // SAFETY: c_dir is a valid NUL-terminated path; the returned descriptor is owned below.
    let dir_fd = unsafe {
        libc::open(
            c_dir.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if dir_fd < 0 {
        return Err(AssetError::NotFound);
    }
    // SAFETY: dir_fd is a fresh descriptor we own.
    let dir_fd = unsafe { OwnedFd::from_raw_fd(dir_fd) };
    // SAFETY: dir_fd is open; c_name is a validated single path component.
    let fd = unsafe {
        libc::openat(
            dir_fd.as_raw_fd(),
            c_name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(AssetError::NotFound);
    }
    // SAFETY: fd is a fresh descriptor we own.
    let file = unsafe { std::fs::File::from_raw_fd(fd) };
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return Err(AssetError::NotFound);
    }
    Ok(file)
}

#[cfg(not(unix))]
pub(super) fn open_blob_no_follow(dir: &Path, name: &str) -> Result<std::fs::File, AssetError> {
    if std::fs::symlink_metadata(dir)
        .map_err(|_| AssetError::NotFound)?
        .file_type()
        .is_symlink()
    {
        return Err(AssetError::NotFound);
    }
    let path = dir.join(name);
    if std::fs::symlink_metadata(&path)
        .map_err(|_| AssetError::NotFound)?
        .file_type()
        .is_symlink()
    {
        return Err(AssetError::NotFound);
    }
    let file = std::fs::File::open(path).map_err(|_| AssetError::NotFound)?;
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return Err(AssetError::NotFound);
    }
    Ok(file)
}
