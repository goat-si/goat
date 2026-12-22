//! What one entry holds and when it was last used, and its removal: aside, checked again, deleted.
//! Whatever cannot be read completely, or holds something a removal must not touch, is kept.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use goat2_host_kit::safe_delete::safe_remove_dir_all;

/// Entries this module moved aside start with this; one left by a crash was checked already.
pub(super) const ASIDE_PREFIX: &str = ".goat-reclaim-";
/// In the name of an entry whose own name was taken when it was to go back.
pub(super) const KEPT_MARK: &str = ".goat-kept-";
const MAX_ENTRIES: u64 = 2_000_000;
const MAX_DEPTH: usize = 150;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Keep {
    /// A Git checkout: it can hold work that exists nowhere else.
    Git,
    /// A socket, pipe or device: some program made it to talk to another.
    Special,
    /// Another file system is mounted inside.
    Mount,
    Unreadable,
    TooLarge,
}

impl Keep {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Git => "git_checkout",
            Self::Special => "socket_or_pipe",
            Self::Mount => "other_file_system",
            Self::Unreadable => "unreadable",
            Self::TooLarge => "too_large_to_check",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Tree {
    pub bytes: u64,
    pub files: u64,
    /// The newest write, metadata change or file read anywhere in the entry.
    pub last_used: SystemTime,
    pub keep: Option<Keep>,
    /// Device and inode of the entry itself (zero off Unix).
    pub id: (u64, u64),
}

/// Whether reading a file counts as using it. Not where the cleanup itself reads the files: its own
/// look would make them used again each time, and they would never go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Reads {
    Count,
    Ignore,
}

/// The newest of an entry's times. `renamed`: this module just renamed it, which sets the change
/// time, so that one says nothing.
fn times(meta: &fs::Metadata, renamed: bool, reads: Reads) -> SystemTime {
    let mut newest = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        use std::time::Duration;
        let at = |secs: i64, nanos: i64| {
            SystemTime::UNIX_EPOCH
                + Duration::new(
                    u64::try_from(secs).unwrap_or(0),
                    u32::try_from(nanos).unwrap_or(0),
                )
        };
        if !renamed {
            newest = newest.max(at(meta.ctime(), meta.ctime_nsec()));
        }
        // Listing a folder sets its access time, and this scan lists every folder.
        if reads == Reads::Count && meta.is_file() {
            newest = newest.max(at(meta.atime(), meta.atime_nsec()));
        }
    }
    #[cfg(not(unix))]
    {
        // An unpacked archive keeps old change times; the creation time is when it came here.
        let _ = (renamed, reads);
        if let Ok(created) = meta.created() {
            newest = newest.max(created);
        }
    }
    newest
}

#[cfg(unix)]
fn identity(meta: &fs::Metadata) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    (meta.dev(), meta.ino())
}

#[cfg(not(unix))]
fn identity(_meta: &fs::Metadata) -> (u64, u64) {
    (0, 0)
}

fn allocated(meta: &fs::Metadata) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        meta.blocks().saturating_mul(512)
    }
    #[cfg(not(unix))]
    {
        meta.len()
    }
}

/// Reads `path` completely, never through a link. `Err`: the entry itself is gone or unreadable.
pub(super) fn inspect(path: &Path, renamed: bool, reads: Reads) -> io::Result<Tree> {
    walk(path, renamed, reads, false)
}

/// As [inspect] for an entry a person chose to delete: a checkout or a socket in it is no reason to
/// keep it, another file system or a part that cannot be read still is.
pub(super) fn inspect_chosen(path: &Path) -> io::Result<Tree> {
    walk(path, false, Reads::Count, true)
}

fn walk(path: &Path, renamed: bool, reads: Reads, chosen: bool) -> io::Result<Tree> {
    let top = fs::symlink_metadata(path)?;
    let mut tree = Tree {
        bytes: allocated(&top),
        files: u64::from(!top.is_dir()),
        last_used: times(&top, renamed, reads),
        keep: None,
        id: identity(&top),
    };
    let mut seen = 0u64;
    let mut stack: Vec<(PathBuf, usize)> = Vec::new();
    if top.is_dir() {
        stack.push((path.to_path_buf(), 0));
    } else if !top.is_file() && !top.file_type().is_symlink() {
        tree.keep = Some(Keep::Special);
    }
    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            tree.keep = Some(Keep::Unreadable);
            return Ok(tree);
        };
        for entry in entries {
            let Ok((name, meta)) = entry.and_then(|e| Ok((e.file_name(), e.metadata()?))) else {
                tree.keep = Some(Keep::Unreadable);
                return Ok(tree);
            };
            seen += 1;
            let kind = meta.file_type();
            let special = !(kind.is_dir() || kind.is_file() || kind.is_symlink());
            let keep = if !chosen && name == ".git" {
                Some(Keep::Git)
            } else if !chosen && special {
                Some(Keep::Special)
            } else if identity(&meta).0 != tree.id.0 {
                Some(Keep::Mount)
            } else if seen > MAX_ENTRIES || depth >= MAX_DEPTH {
                Some(Keep::TooLarge)
            } else {
                None
            };
            if keep.is_some() {
                tree.keep = keep;
                return Ok(tree);
            }
            tree.bytes = tree.bytes.saturating_add(allocated(&meta));
            // The cleanup reads this one to see that the folder is a cache.
            let reads = if name == "CACHEDIR.TAG" {
                Reads::Ignore
            } else {
                reads
            };
            tree.last_used = tree.last_used.max(times(&meta, false, reads));
            if kind.is_dir() {
                stack.push((dir.join(name), depth + 1));
            } else {
                tree.files += 1;
            }
        }
    }
    Ok(tree)
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum NotRemoved {
    /// Used or replaced since it was checked; it is back under its name.
    Changed,
    Failed(String),
}

/// A private name directly in `root`.
pub(super) fn aside_name(root: &Path) -> PathBuf {
    root.join(format!("{ASIDE_PREFIX}{}", uuid::Uuid::new_v4().simple()))
}

/// Moves `path`, an entry that was `checked` before, to its private name `aside`, where nothing can open it by its old name any more, and reads it again. It stays aside
/// only when it is the same entry and nothing in it was used since; otherwise it goes back.
pub(super) fn set_aside(
    path: &Path,
    aside: &Path,
    checked: &Tree,
    reads: Reads,
) -> Result<(), NotRemoved> {
    match fs::rename(path, aside) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(NotRemoved::Changed),
        Err(e) => return Err(NotRemoved::Failed(e.to_string())),
    }
    let same = inspect(aside, true, reads).is_ok_and(|now| {
        now.id == checked.id && now.keep.is_none() && now.last_used <= checked.last_used
    });
    if !same {
        put_back(aside, path);
        return Err(NotRemoved::Changed);
    }
    Ok(())
}

/// A rename that never replaces what has the new name.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let old = CString::new(from.as_os_str().as_bytes()).map_err(io::Error::other)?;
    let new = CString::new(to.as_os_str().as_bytes()).map_err(io::Error::other)?;
    // SAFETY: both names are NUL-terminated and live for the call.
    #[cfg(target_os = "macos")]
    let failed = unsafe { libc::renamex_np(old.as_ptr(), new.as_ptr(), libc::RENAME_EXCL) } != 0;
    // SAFETY: as above; the raw call works with every C library.
    #[cfg(target_os = "linux")]
    let failed = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            old.as_ptr(),
            libc::AT_FDCWD,
            new.as_ptr(),
            1 as libc::c_uint, // RENAME_NOREPLACE
        )
    } != 0;
    if !failed {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    match error.raw_os_error() {
        // A file system without such a rename.
        Some(libc::EINVAL | libc::ENOTSUP | libc::ENOSYS) => rename_if_free(from, to),
        _ => Err(error),
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    rename_if_free(from, to)
}

fn rename_if_free(from: &Path, to: &Path) -> io::Result<()> {
    if fs::symlink_metadata(to).is_ok() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    fs::rename(from, to)
}

/// Never over something that took the name meanwhile: then the entry stays beside it, under a name
/// no later pass treats as checked.
pub(super) fn put_back(aside: &Path, path: &Path) {
    if rename_new(aside, path).is_ok() {
        return;
    }
    let mut kept = path.as_os_str().to_owned();
    kept.push(format!("{KEPT_MARK}{}", uuid::Uuid::new_v4().simple()));
    if let Err(error) = fs::rename(aside, &kept) {
        tracing::warn!(%error, "an entry moved aside for cleanup could not be put back");
    }
}

/// Deletes an entry that already has a private name.
pub(super) fn delete_aside(aside: &Path, root: &Path) -> io::Result<()> {
    if fs::symlink_metadata(aside)?.is_dir() {
        safe_remove_dir_all(aside, Some(root)).map_err(io::Error::other)
    } else {
        fs::remove_file(aside)
    }
}
