use super::*;

/// Write a new blob file under `<thread>/blobs/` (exclusive create, synced) and return its ref.
pub fn write_blob(
    thread_dir: &Path,
    name_hint: &str,
    bytes: &[u8],
    fsync: bool,
) -> Result<BlobRef> {
    let dir = thread_dir.join(BLOB_DIR);
    if !dir.exists() {
        fs::create_dir(&dir)?;
        if fsync {
            sync_dir(thread_dir)?;
        }
    }
    let name = format!("{}-{}.txt", sanitize_name(name_hint), random_hex(8));
    let path = dir.join(&name);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?;
    file.write_all(bytes)?;
    if fsync {
        file.sync_all()?;
        sync_dir(&dir)?;
    }
    Ok(BlobRef {
        path: format!("{BLOB_DIR}/{name}"),
        size_bytes: bytes.len() as u64,
    })
}

fn valid_blob_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Read a blob by its `BlobRef.path` (`blobs/<name>`). The blobs directory and the file are opened
/// without following symlinks.
pub fn read_blob(thread_dir: &Path, blob_path: &str) -> Result<Vec<u8>> {
    let mut file = open_blob(thread_dir, blob_path)?;
    let mut out = Vec::new();
    file.read_to_end(&mut out)?;
    Ok(out)
}

fn open_blob(thread_dir: &Path, blob_path: &str) -> Result<File> {
    let name = blob_path
        .strip_prefix("blobs/")
        .filter(|n| valid_blob_name(n))
        .ok_or_else(|| StoreError::InvalidBlobPath(blob_path.to_owned()))?;
    let file = open_no_follow(&thread_dir.join(BLOB_DIR), name, blob_path)?;
    if !file.metadata()?.is_file() {
        return Err(StoreError::InvalidBlobPath(blob_path.to_owned()));
    }
    Ok(file)
}

/// Read at most `max_bytes` plus one detection byte and check the recorded length.
pub fn read_blob_bounded(thread_dir: &Path, blob: &BlobRef, max_bytes: usize) -> Result<Vec<u8>> {
    let file = open_blob(thread_dir, &blob.path)?;
    read_bounded(file, blob, max_bytes)
}

pub(super) fn read_bounded(
    mut reader: impl Read,
    blob: &BlobRef,
    max_bytes: usize,
) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        let remaining = max_bytes - out.len();
        let request = buffer.len().min(remaining.saturating_add(1));
        let count = reader.read(&mut buffer[..request])?;
        if count == 0 {
            break;
        }
        if count > remaining {
            return Err(StoreError::PayloadTooLarge(format!(
                "blob {} exceeds {max_bytes} bytes",
                blob.path
            )));
        }
        out.extend_from_slice(&buffer[..count]);
    }
    if out.len() as u64 != blob.size_bytes {
        return Err(StoreError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "blob {} has length {}, expected {}",
                blob.path,
                out.len(),
                blob.size_bytes
            ),
        )));
    }
    Ok(out)
}

#[cfg(unix)]
fn open_no_follow(dir: &Path, name: &str, shown: &str) -> Result<File> {
    use std::ffi::CString;
    use std::os::fd::{FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;

    let refuse = |err: std::io::Error| -> StoreError {
        match err.raw_os_error() {
            Some(libc::ELOOP) | Some(libc::ENOTDIR) => {
                StoreError::InvalidBlobPath(shown.to_owned())
            }
            _ => StoreError::Io(err),
        }
    };
    let c_dir = CString::new(dir.as_os_str().as_bytes())
        .map_err(|_| StoreError::InvalidBlobPath(shown.to_owned()))?;
    let c_name = CString::new(name).map_err(|_| StoreError::InvalidBlobPath(shown.to_owned()))?;
    // SAFETY: c_dir is a valid NUL-terminated path; the returned descriptor is owned below.
    let dir_fd = unsafe {
        libc::open(
            c_dir.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if dir_fd < 0 {
        return Err(refuse(std::io::Error::last_os_error()));
    }
    // SAFETY: dir_fd is a fresh descriptor we own.
    let dir_fd = unsafe { OwnedFd::from_raw_fd(dir_fd) };
    use std::os::fd::AsRawFd;
    // SAFETY: dir_fd is open; c_name is a single path component (validated above).
    let fd = unsafe {
        libc::openat(
            dir_fd.as_raw_fd(),
            c_name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(refuse(std::io::Error::last_os_error()));
    }
    // SAFETY: fd is a fresh descriptor we own.
    Ok(unsafe { File::from_raw_fd(fd) })
}

#[cfg(not(unix))]
fn open_no_follow(dir: &Path, name: &str, shown: &str) -> Result<File> {
    if fs::symlink_metadata(dir)?.file_type().is_symlink() {
        return Err(StoreError::InvalidBlobPath(shown.to_owned()));
    }
    let path = dir.join(name);
    if fs::symlink_metadata(&path)?.file_type().is_symlink() {
        return Err(StoreError::InvalidBlobPath(shown.to_owned()));
    }
    Ok(File::open(path)?)
}
