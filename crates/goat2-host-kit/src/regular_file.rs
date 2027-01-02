//! Non-blocking regular-file opening (`O_RDONLY | O_NONBLOCK` + `fstat` on Unix;
//! reparse-point and `FILE_TYPE_DISK` verification on Windows) so FIFOs, sockets,
//! devices, and directories cannot hang host startup, skill/agent loading, or hook reads.

use std::fs::{File, Metadata, OpenOptions};
use std::io::{self, Read};
use std::path::Path;

/// How final-component symbolic links and Windows reparse points are handled when opening.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymlinkPolicy {
    /// Reject final symlinks and reparse points (`O_NOFOLLOW` / `FILE_FLAG_OPEN_REPARSE_POINT`).
    Refuse,
    /// Follow symlinks (e.g. user dotfiles) while still enforcing non-blocking regular-file checks.
    Follow,
}

/// Result of a bounded regular-file read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundedRegularRead {
    pub bytes: Vec<u8>,
    pub truncated: bool,
}

/// Returns `true` for a symbolic link or (on Windows) any reparse point.
pub fn is_link_like(meta: &Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    false
}

/// Opens `path` for reading without blocking on FIFOs or special files, verifying via
/// descriptor metadata (`fstat` on Unix; `GetFileType` + handle attributes on Windows)
/// that the opened handle refers to a regular file.
pub fn open_regular_file(path: &Path, policy: SymlinkPolicy) -> io::Result<File> {
    open_regular_platform(path, policy)
}

/// Opens a regular file for reading while refusing final symlinks and reparse points.
pub fn open_regular_nofollow(path: &Path) -> io::Result<File> {
    open_regular_file(path, SymlinkPolicy::Refuse)
}

/// Opens a regular file for reading, allowing symlinks to regular files while refusing
/// FIFOs, sockets, devices, and directories.
pub fn open_regular_follow(path: &Path) -> io::Result<File> {
    open_regular_file(path, SymlinkPolicy::Follow)
}

/// Reads up to `max_bytes` from a verified regular file, indicating whether the file exceeded the cap.
pub fn read_regular_bounded(
    path: &Path,
    max_bytes: usize,
    policy: SymlinkPolicy,
) -> io::Result<BoundedRegularRead> {
    let file = open_regular_file(path, policy)?;
    let mut bytes = Vec::new();
    file.take(max_bytes as u64 + 1).read_to_end(&mut bytes)?;
    let truncated = bytes.len() > max_bytes;
    bytes.truncate(max_bytes);
    Ok(BoundedRegularRead { bytes, truncated })
}

/// Reads a complete UTF-8 regular file within `max_bytes`, failing if truncated or non-UTF-8.
pub fn read_regular_to_string(
    path: &Path,
    max_bytes: usize,
    policy: SymlinkPolicy,
) -> io::Result<String> {
    let read = read_regular_bounded(path, max_bytes, policy)?;
    if read.truncated {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "regular file exceeds maximum allowed size",
        ));
    }
    String::from_utf8(read.bytes)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "file is not valid UTF-8"))
}

fn verify_regular_handle(file: &File, policy: SymlinkPolicy) -> io::Result<()> {
    let meta = file.metadata()?;
    if policy == SymlinkPolicy::Refuse && is_link_like(&meta) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "symlink or reparse point is not a regular file",
        ));
    }
    if !meta.file_type().is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    Ok(())
}

#[cfg(unix)]
fn open_regular_platform(path: &Path, policy: SymlinkPolicy) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;

    let mut flags = libc::O_NONBLOCK | libc::O_CLOEXEC;
    if policy == SymlinkPolicy::Refuse {
        flags |= libc::O_NOFOLLOW;
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(flags)
        .open(path)?;
    verify_regular_handle(&file, policy)?;
    Ok(file)
}

#[cfg(windows)]
fn is_windows_device_or_pipe_path(path: &Path) -> bool {
    let lower = path.to_string_lossy().to_ascii_lowercase();
    let normalized = lower.replace('/', "\\");
    normalized.starts_with("\\\\.\\") || normalized.starts_with("\\\\?\\pipe\\")
}

#[cfg(windows)]
fn open_regular_platform(path: &Path, policy: SymlinkPolicy) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_TYPE_DISK, GetFileType,
    };

    if is_windows_device_or_pipe_path(path) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "device or pipe path is not a regular file",
        ));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    if policy == SymlinkPolicy::Refuse {
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    // SAFETY: `file` owns a valid Windows handle for the duration of this call.
    let file_type = unsafe { GetFileType(file.as_raw_handle()) };
    if file_type != FILE_TYPE_DISK {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "handle is not a regular disk file",
        ));
    }
    verify_regular_handle(&file, policy)?;
    Ok(file)
}

#[cfg(not(any(unix, windows)))]
fn open_regular_platform(path: &Path, policy: SymlinkPolicy) -> io::Result<File> {
    let file = OpenOptions::new().read(true).open(path)?;
    verify_regular_handle(&file, policy)?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn regular_file_reads_within_bounds_and_reports_truncation() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("note.txt");
        fs::write(&file, "abcdef").unwrap();

        let bounded = read_regular_bounded(&file, 4, SymlinkPolicy::Refuse).unwrap();
        assert_eq!(bounded.bytes, b"abcd");
        assert!(bounded.truncated);

        let full = read_regular_to_string(&file, 6, SymlinkPolicy::Refuse).unwrap();
        assert_eq!(full, "abcdef");

        let err = read_regular_to_string(&file, 4, SymlinkPolicy::Refuse).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(read_regular_bounded(dir.path(), 64, SymlinkPolicy::Refuse).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn unix_fifo_and_special_files_fail_fast_without_blocking() {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;

        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("SKILL.md");
        let c_fifo = CString::new(fifo.as_os_str().as_bytes()).unwrap();
        // SAFETY: `c_fifo` is a valid NUL-terminated path for `mkfifo`.
        let rc = unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) };
        assert_eq!(rc, 0, "mkfifo failed: {}", io::Error::last_os_error());

        let (tx, rx) = std::sync::mpsc::channel();
        let fifo_clone = fifo.clone();
        std::thread::spawn(move || {
            let nofollow = open_regular_nofollow(&fifo_clone).map(|_| ());
            let follow = open_regular_follow(&fifo_clone).map(|_| ());
            let _ = tx.send((nofollow, follow));
        });
        let (nofollow, follow) = rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("opening a Unix FIFO must fail fast without blocking");
        assert!(nofollow.is_err());
        assert!(follow.is_err());

        // Symlink to FIFO also fails fast under both policies.
        let link_to_fifo = dir.path().join("link-fifo");
        std::os::unix::fs::symlink(&fifo, &link_to_fifo).unwrap();
        assert!(open_regular_nofollow(&link_to_fifo).is_err());
        assert!(open_regular_follow(&link_to_fifo).is_err());

        // Symlink to regular file is refused under Refuse, allowed under Follow.
        let target = dir.path().join("real.txt");
        fs::write(&target, "ok").unwrap();
        let link = dir.path().join("link.txt");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(open_regular_nofollow(&link).is_err());
        assert_eq!(
            read_regular_to_string(&link, 64, SymlinkPolicy::Follow).unwrap(),
            "ok"
        );

        // Devices and sockets are refused.
        let socket = dir.path().join("sock");
        let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        assert!(open_regular_nofollow(&socket).is_err());
        assert!(open_regular_nofollow(Path::new("/dev/zero")).is_err());
    }
}
