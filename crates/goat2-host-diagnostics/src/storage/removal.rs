//! Deletes one approved rotated log through a handle on `logs/`, never by a path it checked earlier.

use std::fs;
#[cfg(unix)]
use std::fs::{File, OpenOptions};
use std::path::Path;

use sha2::{Digest, Sha256};
#[cfg(unix)]
use uuid::Uuid;

use super::hex_encode;
#[cfg(unix)]
use super::scan::is_rotated_log_name;
#[cfg(unix)]
use crate::util::token_eq;

/// Identity of one regular file: device, inode, length, modification and change times, and a
/// BLAKE3 digest of its contents. Rewriting, touching or replacing the file changes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
// discipline-allow: suppression-reason off Unix no identity is ever built (nothing is removable there)
#[cfg_attr(not(unix), allow(dead_code))]
pub(super) struct FileIdentity {
    dev: u64,
    ino: u64,
    len: u64,
    modified: (i64, i64),
    changed: (i64, i64),
    content: [u8; 32],
}

/// Largest rotated log whose contents are hashed for its identity; a larger one is reported for a
/// person instead of offered for deletion.
#[cfg(unix)]
const MAX_HASHED_LOG_BYTES: u64 = 64 * 1024 * 1024;

/// BLAKE3 digest of exactly `len` bytes streamed from `reader`; None on error, cap overflow, or length drift.
#[cfg(unix)]
fn content_hash(reader: impl std::io::Read, len: u64) -> Option<[u8; 32]> {
    if len > MAX_HASHED_LOG_BYTES {
        return None;
    }
    let (digest, read_len) = crate::content_hash::hash_reader_bounded(reader, len).ok()?;
    (read_len == len).then_some(digest)
}

impl FileIdentity {
    /// The identity of the regular file at `path`; None when it cannot be established, and always
    /// None off Unix, where GOAT cannot yet delete a file without following a path it checked
    /// earlier (then the file is reported for a person, never offered for deletion).
    #[cfg(unix)]
    pub(super) fn read(path: &Path, meta: &fs::Metadata) -> Option<Self> {
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::OpenOptionsExt;
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
            .open(path)
            .ok()?;
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstat(file.as_raw_fd(), &mut st) } != 0
            || st.st_mode & libc::S_IFMT != libc::S_IFREG
        {
            return None;
        }
        let before = Self::of_stat(&st, [0; 32]);
        let scanned = Self::of_stat(&Self::stat_of(meta), [0; 32]);
        if before != scanned {
            return None;
        }
        let content = content_hash(&file, before.len)?;
        Some(Self { content, ..before })
    }

    #[cfg(not(unix))]
    pub(super) fn read(_path: &Path, _meta: &fs::Metadata) -> Option<Self> {
        None
    }

    /// The fields of `meta` that `of_stat` reads, as a `libc::stat`.
    #[cfg(unix)]
    fn stat_of(meta: &fs::Metadata) -> libc::stat {
        use std::os::unix::fs::MetadataExt;
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        st.st_dev = meta.dev() as _;
        st.st_ino = meta.ino() as _;
        st.st_size = meta.size() as _;
        st.st_mtime = meta.mtime() as _;
        st.st_mtime_nsec = meta.mtime_nsec() as _;
        st.st_ctime = meta.ctime() as _;
        st.st_ctime_nsec = meta.ctime_nsec() as _;
        st
    }

    #[cfg(unix)]
    // `libc::stat` field types differ by platform (dev_t is i32 on macOS, nsec fields are c_long).
    // discipline-allow: suppression-reason the casts are needed where libc::stat field types differ
    #[allow(clippy::unnecessary_cast)]
    fn of_stat(st: &libc::stat, content: [u8; 32]) -> Self {
        Self {
            dev: st.st_dev as u64,
            ino: st.st_ino as u64,
            len: st.st_size as u64,
            modified: (st.st_mtime as i64, st.st_mtime_nsec as i64),
            changed: (st.st_ctime as i64, st.st_ctime_nsec as i64),
            content,
        }
    }
}

pub(super) fn rotated_log_token(rel_path: &str, identity: &FileIdentity) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"storage-item:v3:rotated_logs\0");
    hasher.update(rel_path.as_bytes());
    hasher.update(b"\0");
    for part in [identity.dev, identity.ino, identity.len] {
        hasher.update(part.to_le_bytes());
    }
    for part in [
        identity.modified.0,
        identity.modified.1,
        identity.changed.0,
        identity.changed.1,
    ] {
        hasher.update(part.to_le_bytes());
    }
    hasher.update(identity.content);
    hex_encode(&hasher.finalize())
}

/// Why one approved rotated log was not deleted.
// discipline-allow: suppression-reason off Unix the removal only ever refuses as unsafe
#[cfg_attr(not(unix), allow(dead_code))]
pub(super) enum RemoveRefusal {
    /// It is a different file, or the same file with other contents, than the person approved.
    Changed,
    Unsafe(String),
    Io(String),
}

/// The file name of a rotated log item id (`rotated_logs:logs/<name>`): one plain name directly
/// inside `logs/`, never a path.
#[cfg(unix)]
fn rotated_log_name(id: &str) -> Option<&str> {
    let name = id.strip_prefix("rotated_logs:logs/")?;
    let plain = !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\', '\0'])
        && is_rotated_log_name(name);
    plain.then_some(name)
}

/// Deletes one approved rotated log. `logs/` is opened without following links below the
/// canonical data dir, and every step goes through that handle: the entry is read with
/// `fstatat(AT_SYMLINK_NOFOLLOW)` and must match the approved device, inode, length and times; it
/// is moved with one `renameat` to a private `.storage-clean-<uuid>` name; the moved entry is opened
/// without following links and must be that same inode with the approved length, modification
/// time and contents (a rename changes only the change time); only then is it unlinked. Whatever
/// the rename caught otherwise is put back by `linkat`, which never replaces a file, or kept under a
/// fresh unique name beside it: nothing but the approved file is ever deleted.
#[cfg(unix)]
pub(super) fn remove_rotated_log(
    canonical_root: &Path,
    id: &str,
    approved_token: &str,
) -> Result<u64, RemoveRefusal> {
    use std::ffi::{CStr, CString};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    fn c_name(name: &str) -> Result<CString, RemoveRefusal> {
        CString::new(name)
            .map_err(|_| RemoveRefusal::Unsafe("Refusing to delete an invalid name.".to_owned()))
    }
    fn open_at(dir: i32, name: &CStr, flags: i32) -> Option<OwnedFd> {
        let fd = unsafe {
            libc::openat(
                dir,
                name.as_ptr(),
                flags | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd) })
    }
    /// Puts a moved entry back without ever replacing a file: a hard link under its name, else a
    /// fresh unique name beside it.
    fn restore(dir: i32, moved: &CStr, name: &str) {
        if let Ok(original) = CString::new(name)
            && unsafe { libc::linkat(dir, moved.as_ptr(), dir, original.as_ptr(), 0) } == 0
        {
            unsafe { libc::unlinkat(dir, moved.as_ptr(), 0) };
            return;
        }
        let kept = format!("{name}.storage-kept-{}", Uuid::new_v4().simple());
        if let Ok(kept) = CString::new(kept) {
            unsafe { libc::renameat(dir, moved.as_ptr(), dir, kept.as_ptr()) };
        }
    }

    let Some(name) = rotated_log_name(id) else {
        return Err(RemoveRefusal::Unsafe(
            "Refusing to delete an entry that is not a rotated log.".to_owned(),
        ));
    };
    let root = c_name(&canonical_root.to_string_lossy())?;
    let Some(root) = open_at(libc::AT_FDCWD, &root, libc::O_RDONLY | libc::O_DIRECTORY) else {
        return Err(RemoveRefusal::Io(format!(
            "could not open host data directory: {}",
            std::io::Error::last_os_error()
        )));
    };
    let Some(logs) = open_at(
        root.as_raw_fd(),
        c"logs",
        libc::O_RDONLY | libc::O_DIRECTORY,
    ) else {
        return Err(RemoveRefusal::Unsafe(format!(
            "Refusing to delete: logs is not a plain folder ({}).",
            std::io::Error::last_os_error()
        )));
    };
    let dir = logs.as_raw_fd();
    let name_c = c_name(name)?;
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstatat(dir, name_c.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) } != 0 {
        return Err(RemoveRefusal::Changed);
    }
    if st.st_mode & libc::S_IFMT != libc::S_IFREG {
        return Err(RemoveRefusal::Unsafe(
            "Refusing to delete an entry that is not a regular file.".to_owned(),
        ));
    }
    let at_name = FileIdentity::of_stat(&st, [0; 32]);
    let moved = c_name(&format!(".storage-clean-{}", Uuid::new_v4().simple()))?;
    if unsafe { libc::renameat(dir, name_c.as_ptr(), dir, moved.as_ptr()) } != 0 {
        let err = std::io::Error::last_os_error();
        return Err(if err.kind() == std::io::ErrorKind::NotFound {
            RemoveRefusal::Changed
        } else {
            RemoveRefusal::Io(format!("could not move file aside: {err}"))
        });
    }
    // The moved file, read through its own handle: same inode, length and modification time as
    // checked at its name, and contents that give the approved token with the times seen there.
    let verified = open_at(dir, &moved, libc::O_RDONLY | libc::O_NONBLOCK).and_then(|file| {
        let mut caught: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstat(file.as_raw_fd(), &mut caught) } != 0
            || caught.st_mode & libc::S_IFMT != libc::S_IFREG
        {
            return None;
        }
        let caught = FileIdentity::of_stat(&caught, [0; 32]);
        if (caught.dev, caught.ino, caught.len, caught.modified)
            != (at_name.dev, at_name.ino, at_name.len, at_name.modified)
        {
            return None;
        }
        let content = content_hash(File::from(file), at_name.len)?;
        let identity = FileIdentity { content, ..at_name };
        token_eq(
            &rotated_log_token(&format!("logs/{name}"), &identity),
            approved_token,
        )
        .then_some(identity.len)
    });
    let Some(len) = verified else {
        restore(dir, &moved, name);
        return Err(RemoveRefusal::Changed);
    };
    if unsafe { libc::unlinkat(dir, moved.as_ptr(), 0) } != 0 {
        let err = std::io::Error::last_os_error();
        restore(dir, &moved, name);
        return Err(RemoveRefusal::Io(format!("could not remove file: {err}")));
    }
    Ok(len)
}

/// Off Unix nothing is ever removable (see [FileIdentity::read]); this only refuses.
#[cfg(not(unix))]
pub(super) fn remove_rotated_log(
    _canonical_root: &Path,
    _id: &str,
    _approved_token: &str,
) -> Result<u64, RemoveRefusal> {
    Err(RemoveRefusal::Unsafe(
        "GOAT cannot delete storage safely on this platform; delete the file yourself.".to_owned(),
    ))
}
