use super::directory::{self, StagedUploadDir, new_staging_dir};
use super::policy::{
    canonicalize_clean, has_valid_root_syntax, is_raw_temp_root, is_sensitive_upload_path,
    simplify_path, strip_prefix_fs, strip_verbatim, verify_non_symlink_dir,
};
#[cfg(windows)]
use super::policy::{path_eq_fs, path_inside_fs};
use std::ffi::OsStr;
use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Component, Path, PathBuf};

/// Hard cap per uploaded file (100 MiB) when staging verified descriptors.
const MAX_UPLOAD_FILE_BYTES: u64 = 100 * 1024 * 1024;

/// A verified upload file, or a directory of them, copied directly from its `O_NOFOLLOW`-opened file descriptor into a
/// private host-owned staging directory so Chromium cannot observe a workspace TOCTOU swap.
pub(crate) struct StagedUpload {
    pub(crate) dir: StagedUploadDir,
    pub(crate) root: PathBuf,
    pub(crate) path: PathBuf,
    /// The path is a whole directory: only a `webkitdirectory` input may get it.
    pub(crate) is_directory: bool,
}

pub(super) fn sanitize_basename(name: &OsStr) -> String {
    let raw = name.to_string_lossy();
    let cleaned: String = raw
        .chars()
        .filter(|&c| c != '/' && c != '\\' && c != '\0' && !c.is_control())
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." || cleaned.len() > 200 {
        "upload".to_owned()
    } else {
        cleaned
    }
}

fn stage_from_open_file(mut src: fs::File, leaf_seg: &OsStr) -> Result<StagedUpload, &'static str> {
    let meta = src.metadata().map_err(|_| "upload file stat failed")?;
    if !meta.is_file() {
        return Err("upload path must be a regular file");
    }
    if meta.len() > MAX_UPLOAD_FILE_BYTES {
        return Err("upload file exceeds 100 MiB size limit");
    }

    let folder = new_staging_dir()?;
    let canonical_root =
        fs::canonicalize(folder.path()).map_err(|_| "staging canonicalize failed")?;
    let guard = StagedUploadDir::new(folder);
    let safe_name = sanitize_basename(leaf_seg);
    let dest_path = canonical_root.join(&safe_name);

    let mut open_opts = fs::OpenOptions::new();
    open_opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        open_opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let mut dst = open_opts
        .open(&dest_path)
        .map_err(|_| "failed to create staged upload file")?;

    let mut total: u64 = 0;
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = src
            .read(&mut buf)
            .map_err(|_| "failed to read verified upload file")?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if total > MAX_UPLOAD_FILE_BYTES {
            return Err("upload file exceeds 100 MiB size limit");
        }
        dst.write_all(&buf[..n])
            .map_err(|_| "failed to write staged upload file")?;
    }
    dst.flush().map_err(|_| "failed to flush staged upload")?;
    drop(dst);

    let canonical_dest = fs::canonicalize(&dest_path).map_err(|_| "staged canonicalize failed")?;
    if !canonical_dest.starts_with(&canonical_root) {
        return Err("staged upload path escaped staging root");
    }
    Ok(StagedUpload {
        dir: guard,
        root: canonical_root,
        path: canonical_dest,
        is_directory: false,
    })
}

/// Validates a single upload file path against `allowed_roots`, opens it symlink-free with
/// `O_NOFOLLOW`, and stages its verified bytes from the open descriptor into a private `0700`
/// directory so downstream browser consumption is immune to workspace TOCTOU swaps. A directory is
/// staged whole under its own name, or not at all.
pub(crate) fn stage_upload_file_path(
    raw: &str,
    allowed_roots: &[PathBuf],
) -> Result<StagedUpload, &'static str> {
    match open_verified(raw, allowed_roots)? {
        Verified::File(file, leaf) => stage_from_open_file(file, &leaf),
        Verified::Directory(root, segments) => {
            let segments: Vec<&OsStr> = segments.iter().map(|s| s.as_os_str()).collect();
            directory::stage_directory(&root, &segments, directory::DIRECTORY_LIMITS)
        }
    }
}

/// Whether a refused upload path names a place outside every upload folder, so the refusal can explain the folder
/// rule. It decides nothing about an upload. It reads only the path's text, never the file, so the answer does not
/// tell whether the file exists; a path that could be uploaded from nowhere is not explained.
pub(crate) fn is_outside_upload_folders(raw: &str, allowed_roots: &[PathBuf]) -> bool {
    let clean = if cfg!(windows) {
        strip_verbatim(raw)
    } else {
        raw.to_owned()
    };
    let path = Path::new(&clean);
    if !has_valid_root_syntax(path) || is_sensitive_upload_path(path) {
        return false;
    }
    !allowed_roots.iter().any(|root| {
        strip_prefix_fs(path, &simplify_path(root.clone())).is_some()
            || canonicalize_clean(root).is_ok_and(|real| strip_prefix_fs(path, &real).is_some())
    })
}

#[cfg(test)]
pub(super) fn validate_upload_file_path(
    raw: &str,
    allowed_roots: &[PathBuf],
) -> Result<PathBuf, &'static str> {
    let Verified::File(..) = open_verified(raw, allowed_roots)? else {
        return Err("upload path must be a regular file");
    };
    canonicalize_clean(Path::new(raw)).map_err(|_| "canonicalize failed")
}

/// What a verified upload path names.
enum Verified {
    File(fs::File, std::ffi::OsString),
    /// The canonical root and the directory's path below it.
    Directory(PathBuf, Vec<std::ffi::OsString>),
}

fn open_verified(raw: &str, allowed_roots: &[PathBuf]) -> Result<Verified, &'static str> {
    if raw.is_empty()
        || raw.len() > 4096
        || raw.bytes().any(|b| b < 0x20 || b == 0x7f)
        || allowed_roots.is_empty()
    {
        return Err("upload path is not within an authorized workspace root");
    }

    let clean_raw = if cfg!(windows) {
        strip_verbatim(raw)
    } else {
        raw.to_owned()
    };
    let path = Path::new(&clean_raw);
    if !path.is_absolute() {
        return Err("upload path must be absolute");
    }
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("upload path must not contain parent-directory traversal");
    }
    if is_sensitive_upload_path(path) {
        return Err("upload path targets a restricted secret or credential file");
    }

    for root in allowed_roots {
        let Some(canonical_root) = verify_non_symlink_dir(root) else {
            continue;
        };
        if canonical_root.parent().is_none()
            || is_raw_temp_root(&canonical_root)
            || is_sensitive_upload_path(&canonical_root)
        {
            continue;
        }

        let clean_root = simplify_path(root.clone());
        let Some(segments) =
            strip_prefix_fs(path, &canonical_root).or_else(|| strip_prefix_fs(path, &clean_root))
        else {
            continue;
        };
        if segments.is_empty() {
            continue;
        }
        let mut canonical_candidate = canonical_root.clone();
        for seg in &segments {
            canonical_candidate.push(seg);
        }
        if is_sensitive_upload_path(&canonical_candidate) {
            return Err("upload path targets a restricted secret or credential file");
        }

        if directory::is_directory_under(&canonical_root, &segments) {
            let segments = segments.iter().map(|s| s.to_os_string()).collect();
            return Ok(Verified::Directory(canonical_root, segments));
        }
        if let Ok(opened) = open_under_canonical_root(&canonical_root, &segments) {
            let leaf = segments[segments.len() - 1].to_os_string();
            return Ok(Verified::File(opened, leaf));
        }
    }

    Err("upload path is outside authorized workspace roots or traverses a symlink")
}

#[cfg(unix)]
pub(super) fn open_under_canonical_root(
    canonical_root: &Path,
    segments: &[&OsStr],
) -> Result<fs::File, &'static str> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;

    let root_c = CString::new(canonical_root.as_os_str().as_bytes()).map_err(|_| "invalid root")?;
    // SAFETY: `root_c` is a NUL-terminated path; return fd is checked >= 0 and wrapped in OwnedFd.
    let root_raw = unsafe {
        libc::open(
            root_c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if root_raw < 0 {
        return Err("authorized root could not be opened");
    }
    // SAFETY: `root_raw` is a freshly opened valid file descriptor.
    let mut dir_fd = unsafe { OwnedFd::from_raw_fd(root_raw) };

    let (parents, leaf) = segments.split_at(segments.len() - 1);
    for seg in parents {
        let seg_c = CString::new(seg.as_bytes()).map_err(|_| "invalid segment")?;
        // SAFETY: `dir_fd` is a valid directory fd and `seg_c` is NUL-terminated.
        let next_raw = unsafe {
            libc::openat(
                dir_fd.as_raw_fd(),
                seg_c.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if next_raw < 0 {
            return Err("upload path traverses symlink or missing directory");
        }
        // SAFETY: `next_raw` is a freshly opened valid file descriptor.
        dir_fd = unsafe { OwnedFd::from_raw_fd(next_raw) };
    }

    let leaf_seg = leaf[0];
    let leaf_c = CString::new(leaf_seg.as_bytes()).map_err(|_| "invalid filename")?;
    // SAFETY: `dir_fd` is a valid directory fd and `leaf_c` is NUL-terminated.
    let file_raw = unsafe {
        libc::openat(
            dir_fd.as_raw_fd(),
            leaf_c.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    };
    if file_raw < 0 {
        return Err("upload file is a symlink, unreadable, or missing");
    }
    // SAFETY: `file_raw` is a freshly opened valid file descriptor.
    let file_fd = unsafe { OwnedFd::from_raw_fd(file_raw) };

    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: `file_fd` is valid and `st` is writable.
    if unsafe { libc::fstat(file_fd.as_raw_fd(), &mut st) } != 0 {
        return Err("upload file stat failed");
    }
    if (st.st_mode & libc::S_IFMT) != libc::S_IFREG {
        return Err("upload path must be a regular file");
    }
    drop(dir_fd);

    Ok(fs::File::from(file_fd))
}

#[cfg(windows)]
fn final_path_for_open_handle(file: &fs::File) -> Result<PathBuf, &'static str> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt as _;
    use std::os::windows::io::AsRawHandle as _;

    // Standard Win32 kernel32 API (always linked on Windows): resolves the canonical path of the
    // ALREADY-OPEN file handle so containment is bound to the handle rather than a mutable pathname.
    unsafe extern "system" {
        fn GetFinalPathNameByHandleW(
            hfile: *mut core::ffi::c_void,
            lpszfilepath: *mut u16,
            cchfilepath: u32,
            dwflags: u32,
        ) -> u32;
    }
    const FILE_NAME_NORMALIZED: u32 = 0x0;

    let handle = file.as_raw_handle();
    // SAFETY: querying required buffer length with null/0 is defined by Win32 GetFinalPathNameByHandleW.
    let needed =
        unsafe { GetFinalPathNameByHandleW(handle, std::ptr::null_mut(), 0, FILE_NAME_NORMALIZED) };
    if needed == 0 || needed > 32_768 {
        return Err("handle final path query failed");
    }
    let mut buf = vec![0u16; needed as usize];
    // SAFETY: `buf` has length `needed` u16 units as reported by the prior call.
    let written = unsafe {
        GetFinalPathNameByHandleW(handle, buf.as_mut_ptr(), needed, FILE_NAME_NORMALIZED)
    };
    if written == 0 || written >= needed {
        return Err("handle final path read failed");
    }
    let raw = PathBuf::from(OsString::from_wide(&buf[..written as usize]));
    Ok(simplify_path(raw))
}

#[cfg(not(unix))]
pub(super) fn open_under_canonical_root(
    canonical_root: &Path,
    segments: &[&OsStr],
) -> Result<fs::File, &'static str> {
    let mut joined = canonical_root.to_path_buf();
    for (idx, seg) in segments.iter().enumerate() {
        joined.push(seg);
        let meta = fs::symlink_metadata(&joined).map_err(|_| "upload path missing")?;
        if meta.file_type().is_symlink() {
            return Err("upload path must not traverse symlinks");
        }
        if idx + 1 < segments.len() {
            if !meta.is_dir() {
                return Err("upload parent is not a directory");
            }
        } else if !meta.is_file() {
            return Err("upload path must be a regular file");
        }
    }
    #[cfg(windows)]
    let file = {
        use std::os::windows::fs::{MetadataExt as _, OpenOptionsExt as _};
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        let f = fs::OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&joined)
            .map_err(|_| "upload file not readable")?;
        let meta = f.metadata().map_err(|_| "upload file stat failed")?;
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 || !meta.is_file() {
            return Err("upload path is a reparse point or not a regular file");
        }
        // Bind containment directly to the opened handle via GetFinalPathNameByHandleW.
        let handle_final = final_path_for_open_handle(&f)?;
        if !path_eq_fs(&handle_final, &joined)
            || !path_inside_fs(&handle_final, canonical_root)
            || is_sensitive_upload_path(&handle_final)
        {
            return Err("opened upload handle escaped authorized root");
        }
        f
    };
    #[cfg(not(windows))]
    let file = {
        let f = fs::File::open(&joined).map_err(|_| "upload file not readable")?;
        let meta = f.metadata().map_err(|_| "upload file stat failed")?;
        if !meta.is_file() {
            return Err("upload path must be a regular file");
        }
        let canonical_leaf = fs::canonicalize(&joined).map_err(|_| "canonicalize failed")?;
        if canonical_leaf != joined || !canonical_leaf.starts_with(canonical_root) {
            return Err("upload path escaped authorized root");
        }
        f
    };
    Ok(file)
}
