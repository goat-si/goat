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
    let name = format!(
        "{}-{}.{}",
        sanitize_name(name_hint),
        random_hex(8),
        extension_of(bytes)
    );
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

/// The file name extension: a picture gets its own, so that a person's viewer opens it; all else is text.
fn extension_of(bytes: &[u8]) -> &'static str {
    match bytes {
        [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, ..] => "png",
        [0xFF, 0xD8, 0xFF, ..] => "jpg",
        [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => "gif",
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => "webp",
        _ => "txt",
    }
}

pub(crate) fn valid_blob_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Read a blob by its `BlobRef.path` (`blobs/<name>`). The blobs directory and the file are opened
/// without following symlinks. A blob whose loose file is gone is read from the thread's cold pack
/// ([super::pack]) when the pack holds it; otherwise the loose file's error stands.
pub fn read_blob(thread_dir: &Path, blob_path: &str) -> Result<Vec<u8>> {
    match open_blob(thread_dir, blob_path) {
        Ok(mut file) => {
            let mut out = Vec::new();
            file.read_to_end(&mut out)?;
            Ok(out)
        }
        Err(missing) => match packed(thread_dir, blob_path, &missing)? {
            Some((mut pack, name)) => pack.read(&name)?.ok_or(missing),
            None => Err(missing),
        },
    }
}

/// The thread's pack and the blob's name when `missing` is the loose file's not-found error and
/// the pack holds that name. Any other loose-file error (a link, a folder, a bad name) never falls
/// back to the pack.
fn packed(
    thread_dir: &Path,
    blob_path: &str,
    missing: &StoreError,
) -> Result<Option<(super::pack::Pack, String)>> {
    let StoreError::Io(e) = missing else {
        return Ok(None);
    };
    if e.kind() != std::io::ErrorKind::NotFound {
        return Ok(None);
    }
    let Some(name) = blob_path.strip_prefix("blobs/") else {
        return Ok(None);
    };
    let Some(pack) = super::pack::Pack::open(thread_dir)? else {
        return Ok(None);
    };
    if pack.len_of(name).is_none() {
        return Ok(None);
    }
    Ok(Some((pack, name.to_owned())))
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

/// The bytes of the loose file `blobs/<name>` (opened like [read_blob], never from the pack).
pub(crate) fn read_loose(thread_dir: &Path, name: &str) -> Result<Vec<u8>> {
    let mut file = open_blob(thread_dir, &format!("{BLOB_DIR}/{name}"))?;
    let mut out = Vec::new();
    file.read_to_end(&mut out)?;
    Ok(out)
}

/// Read at most `max_bytes` plus one detection byte and check the recorded length.
pub fn read_blob_bounded(thread_dir: &Path, blob: &BlobRef, max_bytes: usize) -> Result<Vec<u8>> {
    match open_blob(thread_dir, &blob.path) {
        Ok(file) => read_bounded(file, blob, max_bytes),
        Err(missing) => match packed(thread_dir, &blob.path, &missing)? {
            Some((mut pack, name)) => {
                // The index says how long it is: one over the limit is refused before any
                // decompression, as a loose file is refused after max_bytes + 1 bytes.
                if pack.len_of(&name).is_some_and(|len| len > max_bytes as u64) {
                    return Err(StoreError::PayloadTooLarge(format!(
                        "blob {} exceeds {max_bytes} bytes",
                        blob.path
                    )));
                }
                let bytes = pack.read(&name)?.ok_or(missing)?;
                read_bounded(bytes.as_slice(), blob, max_bytes)
            }
            None => Err(missing),
        },
    }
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
pub(super) fn open_no_follow(dir: &Path, name: &str, shown: &str) -> Result<File> {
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
            // O_NONBLOCK: a FIFO planted under a blob name must not block the read (and the
            // thread lock held around it); the caller refuses anything but a regular file.
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
        )
    };
    if fd < 0 {
        return Err(refuse(std::io::Error::last_os_error()));
    }
    // SAFETY: fd is a fresh descriptor we own.
    Ok(unsafe { File::from_raw_fd(fd) })
}

#[cfg(not(unix))]
pub(super) fn open_no_follow(dir: &Path, name: &str, shown: &str) -> Result<File> {
    if fs::symlink_metadata(dir)?.file_type().is_symlink() {
        return Err(StoreError::InvalidBlobPath(shown.to_owned()));
    }
    let path = dir.join(name);
    if fs::symlink_metadata(&path)?.file_type().is_symlink() {
        return Err(StoreError::InvalidBlobPath(shown.to_owned()));
    }
    Ok(File::open(path)?)
}
