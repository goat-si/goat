//! Authorized-root containment and `O_NOFOLLOW` verification for browser `tab_upload` paths.
//!
//! Fails closed whenever `allowed_roots` is empty, a path is relative or contains `..`, any
//! component below the canonical root is a symlink, or the leaf is not a readable regular file.

use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Component, Path, PathBuf};

/// Hard cap per uploaded file (100 MiB) when staging verified descriptors.
const MAX_UPLOAD_FILE_BYTES: u64 = 100 * 1024 * 1024;

/// RAII handle for a private (`0700` on Unix) upload staging directory.
/// Automatically removes the staged file(s) when the owning tab closes or drops.
pub(super) struct StagedUploadDir(PathBuf);

impl Drop for StagedUploadDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A verified upload file copied directly from its `O_NOFOLLOW`-opened file descriptor into a
/// private host-owned staging directory so Chromium cannot observe a workspace TOCTOU swap.
pub(super) struct StagedUpload {
    pub(super) dir: StagedUploadDir,
    pub(super) root: PathBuf,
    pub(super) path: PathBuf,
}

fn sanitize_basename(name: &std::ffi::OsStr) -> String {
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

fn stage_from_open_file(
    mut src: fs::File,
    leaf_seg: &std::ffi::OsStr,
) -> Result<StagedUpload, &'static str> {
    let meta = src.metadata().map_err(|_| "upload file stat failed")?;
    if !meta.is_file() {
        return Err("upload path must be a regular file");
    }
    if meta.len() > MAX_UPLOAD_FILE_BYTES {
        return Err("upload file exceeds 100 MiB size limit");
    }

    let dir_path = std::env::temp_dir().join(format!("goat2-up-{}", crate::util::new_id("s")));
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder
        .create(&dir_path)
        .map_err(|_| "failed to create upload staging dir")?;
    let guard = StagedUploadDir(dir_path.clone());
    let canonical_root = fs::canonicalize(&dir_path).map_err(|_| "staging canonicalize failed")?;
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
    })
}

/// Validates a single upload file path against `allowed_roots`, opens it symlink-free with
/// `O_NOFOLLOW`, and stages its verified bytes from the open descriptor into a private `0700`
/// directory so downstream browser consumption is immune to workspace TOCTOU swaps.
pub(super) fn stage_upload_file_path(
    raw: &str,
    allowed_roots: &[PathBuf],
) -> Result<StagedUpload, &'static str> {
    let (file, leaf_seg) = open_verified_file(raw, allowed_roots)?;
    stage_from_open_file(file, &leaf_seg)
}

#[cfg(test)]
pub(super) fn validate_upload_file_path(
    raw: &str,
    allowed_roots: &[PathBuf],
) -> Result<PathBuf, &'static str> {
    let (_file, _leaf) = open_verified_file(raw, allowed_roots)?;
    fs::canonicalize(raw).map_err(|_| "canonicalize failed")
}

fn open_verified_file(
    raw: &str,
    allowed_roots: &[PathBuf],
) -> Result<(fs::File, std::ffi::OsString), &'static str> {
    if raw.is_empty()
        || raw.len() > 4096
        || raw.bytes().any(|b| b < 0x20 || b == 0x7f)
        || allowed_roots.is_empty()
    {
        return Err("upload path is not within an authorized workspace root");
    }

    let path = Path::new(raw);
    if !path.is_absolute() {
        return Err("upload path must be absolute");
    }
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("upload path must not contain parent-directory traversal");
    }

    for root in allowed_roots {
        if !root.is_absolute() {
            continue;
        }
        let Ok(canonical_root) = fs::canonicalize(root) else {
            continue;
        };
        let Ok(root_meta) = fs::metadata(&canonical_root) else {
            continue;
        };
        if !root_meta.is_dir() {
            continue;
        }

        let relative = path
            .strip_prefix(&canonical_root)
            .or_else(|_| path.strip_prefix(root))
            .ok();
        let Some(rel) = relative else {
            continue;
        };

        let mut segments: Vec<&std::ffi::OsStr> = Vec::new();
        let mut valid_rel = true;
        for comp in rel.components() {
            match comp {
                Component::Normal(seg) => segments.push(seg),
                Component::CurDir => {}
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    valid_rel = false;
                    break;
                }
            }
        }
        if !valid_rel || segments.is_empty() {
            continue;
        }

        if let Ok(opened) = open_under_canonical_root(&canonical_root, &segments) {
            return Ok((opened, segments[segments.len() - 1].to_os_string()));
        }
    }

    Err("upload path is outside authorized workspace roots or traverses a symlink")
}

#[cfg(unix)]
fn open_under_canonical_root(
    canonical_root: &Path,
    segments: &[&std::ffi::OsStr],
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
    Ok(PathBuf::from(OsString::from_wide(&buf[..written as usize])))
}

#[cfg(not(unix))]
fn open_under_canonical_root(
    canonical_root: &Path,
    segments: &[&std::ffi::OsStr],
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
        if handle_final != joined || !handle_final.starts_with(canonical_root) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn fails_closed_without_roots_and_allows_regular_files_within_root() {
        let root = TempDir::new().unwrap();
        let outside = TempDir::new().unwrap();
        let nested = root.path().join("sub");
        fs::create_dir_all(&nested).unwrap();
        let good = nested.join("ok.txt");
        fs::write(&good, "hello").unwrap();
        let bad_outside = outside.path().join("secret.txt");
        fs::write(&bad_outside, "secret").unwrap();

        // Empty roots -> always rejected
        assert!(validate_upload_file_path(good.to_str().unwrap(), &[]).is_err());

        // Inside root -> allowed & canonicalized
        let verified =
            validate_upload_file_path(good.to_str().unwrap(), &[root.path().to_path_buf()])
                .expect("regular file inside root should pass");
        assert_eq!(verified, fs::canonicalize(&good).unwrap());

        // Outside root -> rejected
        assert!(
            validate_upload_file_path(bad_outside.to_str().unwrap(), &[root.path().to_path_buf()])
                .is_err()
        );

        // Traversal via .. -> rejected
        let traversal = format!(
            "{}/sub/../../{}/secret.txt",
            root.path().display(),
            outside.path().file_name().unwrap().to_string_lossy()
        );
        assert!(validate_upload_file_path(&traversal, &[root.path().to_path_buf()]).is_err());

        // Relative path, directory, nonexistent -> rejected
        assert!(validate_upload_file_path("sub/ok.txt", &[root.path().to_path_buf()]).is_err());
        assert!(
            validate_upload_file_path(nested.to_str().unwrap(), &[root.path().to_path_buf()])
                .is_err()
        );
        assert!(
            validate_upload_file_path(
                root.path().join("missing.txt").to_str().unwrap(),
                &[root.path().to_path_buf()]
            )
            .is_err()
        );
    }

    #[cfg(unix)]
    #[test]
    fn rejects_leaf_and_directory_symlinks_with_o_nofollow() {
        use std::os::unix::fs::symlink;

        let root = TempDir::new().unwrap();
        let outside = TempDir::new().unwrap();
        let inside_real = root.path().join("real.txt");
        fs::write(&inside_real, "inside").unwrap();
        let outside_real = outside.path().join("passwd.txt");
        fs::write(&outside_real, "secret").unwrap();

        let escape_leaf = root.path().join("escape.txt");
        symlink(&outside_real, &escape_leaf).unwrap();
        assert!(
            validate_upload_file_path(escape_leaf.to_str().unwrap(), &[root.path().to_path_buf()])
                .is_err()
        );

        let internal_leaf = root.path().join("alias.txt");
        symlink(&inside_real, &internal_leaf).unwrap();
        assert!(
            validate_upload_file_path(
                internal_leaf.to_str().unwrap(),
                &[root.path().to_path_buf()]
            )
            .is_err()
        );

        let dir_link = root.path().join("linked-dir");
        symlink(outside.path(), &dir_link).unwrap();
        let via_dir_link = dir_link.join("passwd.txt");
        assert!(
            validate_upload_file_path(via_dir_link.to_str().unwrap(), &[root.path().to_path_buf()])
                .is_err()
        );
    }
}
