use std::fs::File;
use std::path::Path;
#[cfg(windows)]
use std::path::PathBuf;

use crate::files::file_io;
#[cfg(windows)]
use crate::files::file_io::InternalGuard;
#[cfg(windows)]
use crate::files::policy::{self, AccessPurpose, ThreadInternalScope};

use super::HostMediaReject;

#[cfg(unix)]
pub(in super::super) fn open_canonical_no_follow(
    canonical_path: &Path,
    expected_identity: Option<(u64, u64)>,
) -> Result<(File, u64, u64, u64), HostMediaReject> {
    use crate::files::anchored;
    use std::os::unix::fs::MetadataExt;

    let parent = canonical_path.parent().ok_or(HostMediaReject::Outside)?;
    let name = canonical_path.file_name().ok_or(HostMediaReject::Outside)?;
    let dir = anchored::open_root(parent).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => HostMediaReject::NotFound,
        _ => HostMediaReject::Outside,
    })?;
    let file = anchored::open_file_at(&dir, name).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => HostMediaReject::NotFound,
        _ => HostMediaReject::Outside,
    })?;
    let meta = file.metadata().map_err(|_| HostMediaReject::Outside)?;
    if !meta.is_file() {
        return Err(HostMediaReject::Outside);
    }
    let (dev, ino) = (meta.dev(), meta.ino());
    if let Some((exp_dev, exp_ino)) = expected_identity
        && (dev, ino) != (exp_dev, exp_ino)
    {
        return Err(HostMediaReject::NotFound);
    }
    Ok((file, meta.len(), dev, ino))
}

/// Normalizes a Windows path (stripping `\\?\` / `\\?\UNC\`, converting `/` -> `\`, trimming
/// trailing `\` unless drive root like `C:\`, and lowercasing) and checks whether `path` is equal
/// to `root` or strictly nested below `root` on a `\` component boundary (preventing
/// `\\server\share` from matching `\\server\share2\secret.png`).
pub(crate) fn path_within_windows_root(path: &Path, root: &Path) -> bool {
    fn fold(p: &Path) -> String {
        let stripped = super::super::agent_files::strip_verbatim(&p.to_string_lossy());
        let mut s = stripped.replace('/', "\\").to_lowercase();
        while s.len() > 1 && s.ends_with('\\') && !(s.len() == 3 && s.as_bytes()[1] == b':') {
            s.pop();
        }
        s
    }
    let p = fold(path);
    let r = fold(root);
    if r.is_empty() {
        return false;
    }
    if p == r {
        return true;
    }
    if r.ends_with('\\') {
        p.starts_with(&r)
    } else {
        p.strip_prefix(&r)
            .is_some_and(|rest| rest.starts_with('\\'))
    }
}

pub(super) fn is_network_path_within_root(
    path: &Path,
    allowed_network_root: Option<&Path>,
) -> bool {
    if !file_io::is_network_path(path) {
        return true;
    }
    allowed_network_root
        .and_then(|r| std::fs::canonicalize(r).ok())
        .is_some_and(|rr| {
            if cfg!(windows) {
                path_within_windows_root(path, &rr)
            } else {
                path.starts_with(&rr)
            }
        })
}

#[cfg(windows)]
pub(crate) fn open_windows_handle_verified(
    canonical_path: &Path,
    allowed_network_root: Option<&Path>,
    internal_check: Option<(&InternalGuard, Option<&ThreadInternalScope>)>,
) -> Result<(File, u64, PathBuf), HostMediaReject> {
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::os::windows::io::AsRawHandle;

    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    const FILE_TYPE_DISK: u32 = 0x0001;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileType(handle: *mut std::ffi::c_void) -> u32;
        fn GetFinalPathNameByHandleW(
            handle: *mut std::ffi::c_void,
            path: *mut u16,
            len: u32,
            flags: u32,
        ) -> u32;
    }

    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(canonical_path)
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => HostMediaReject::NotFound,
            _ => HostMediaReject::Outside,
        })?;
    let meta = file.metadata().map_err(|_| HostMediaReject::Outside)?;
    if !meta.is_file() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return Err(HostMediaReject::Outside);
    }
    let handle = file.as_raw_handle();
    // SAFETY: `file` holds a live OS file handle for the duration of both kernel32 calls.
    if unsafe { GetFileType(handle) } != FILE_TYPE_DISK {
        return Err(HostMediaReject::Outside);
    }
    // SAFETY: null buffer queries the required UTF-16 length for the live handle.
    let needed = unsafe { GetFinalPathNameByHandleW(handle, std::ptr::null_mut(), 0, 0) };
    if needed == 0 || needed > 32768 {
        return Err(HostMediaReject::Outside);
    }
    let mut buffer = vec![0u16; needed as usize];
    // SAFETY: `buffer` has `needed` writable UTF-16 elements.
    let written = unsafe { GetFinalPathNameByHandleW(handle, buffer.as_mut_ptr(), needed, 0) };
    if written == 0 || written >= needed {
        return Err(HostMediaReject::Outside);
    }
    let raw_final = std::ffi::OsString::from_wide(&buffer[..written as usize]);
    let final_str = super::super::agent_files::strip_verbatim(&raw_final.to_string_lossy());
    let final_path = PathBuf::from(&final_str);

    if !is_network_path_within_root(&final_path, allowed_network_root) {
        return Err(HostMediaReject::Outside);
    }
    if policy::is_sensitive_path(&final_path, AccessPurpose::MediaAsset) {
        return Err(HostMediaReject::Sensitive);
    }
    if let Some((guard, scope)) = internal_check
        && guard.is_blocked_resolved_for(&final_path, AccessPurpose::MediaAsset, scope)
    {
        return Err(HostMediaReject::Outside);
    }
    let expected_str = super::super::agent_files::strip_verbatim(&canonical_path.to_string_lossy());
    if final_str.replace('/', "\\").to_lowercase() != expected_str.replace('/', "\\").to_lowercase()
    {
        return Err(HostMediaReject::NotFound);
    }
    Ok((file, meta.len(), final_path))
}
