//! Opening and publishing under a workspace folder without following links (lane P3-F, reviews on
//! 2a5a534cc and 0b8e879b3). A path checked to be inside the workspace can have an ancestor swapped
//! for a link before it is opened by name. On Unix every open here walks from `/` one name at a time
//! with `O_NOFOLLOW` along the canonical (link-free) workspace root, then on below it, so a link
//! swapped in anywhere (above the root included) fails the open instead of leading elsewhere. Writes
//! then create, link, exchange and rename relative to the parent folder they hold. Windows has no
//! `openat`; its callers stay on the checked-then-named path (documented residual).

use std::ffi::{CString, OsStr};
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path};

fn name(segment: &OsStr) -> io::Result<CString> {
    if segment.is_empty() || segment == "." || segment == ".." || segment.as_bytes().contains(&b'/')
    {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    CString::new(segment.as_bytes()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))
}

fn owned(fd: libc::c_int) -> io::Result<OwnedFd> {
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `fd` was just returned by a successful open and nothing else owns it.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn check(code: libc::c_int) -> io::Result<()> {
    if code < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// The workspace root at its canonical path, walked from `/` without following any link: a folder
/// above or at the root swapped for a link since it was resolved fails here (review on 0b8e879b3).
pub fn open_root(root: &Path) -> io::Result<OwnedFd> {
    if !root.is_absolute() {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    // SAFETY: a valid NUL-terminated string.
    let mut dir = owned(unsafe {
        libc::open(
            c"/".as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    })?;
    for component in root.components() {
        match component {
            Component::RootDir => {}
            Component::Normal(segment) => dir = open_dir_at(&dir, segment)?,
            _ => return Err(io::Error::from(io::ErrorKind::InvalidInput)),
        }
    }
    Ok(dir)
}

/// The folder `segment` inside `dir`, refused when it is a link (`ELOOP`/`ENOTDIR`).
pub fn open_dir_at(dir: &OwnedFd, segment: &OsStr) -> io::Result<OwnedFd> {
    let segment = name(segment)?;
    // SAFETY: valid descriptor and NUL-terminated name.
    owned(unsafe {
        libc::openat(
            dir.as_raw_fd(),
            segment.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    })
}

/// The folder at `relative` (plain names only) under the held `root`, with no link on the way.
pub fn open_dir_in(root: &OwnedFd, relative: &Path) -> io::Result<OwnedFd> {
    let mut dir = root.try_clone()?;
    for component in relative.components() {
        let Component::Normal(segment) = component else {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        };
        dir = open_dir_at(&dir, segment)?;
    }
    Ok(dir)
}

/// [open_dir_in] from a fresh [open_root] walk.
pub fn open_dir_under(root: &Path, relative: &Path) -> io::Result<OwnedFd> {
    open_dir_in(&open_root(root)?, relative)
}

/// The file at `relative` under the held `root` opened for reading, with no link on the way.
pub fn open_file_in(root: &OwnedFd, relative: &Path) -> io::Result<File> {
    let (_, file, _) = open_file_in_with_parent(root, relative)?;
    Ok(file)
}

/// Like [`open_file_in`], also returning the held parent directory descriptor and leaf name so
/// callers can verify `(dev, ino)` at the parent entry before and after streaming reads.
/// When `avoid` is `Some((dev, ino))`, any directory along `relative` matching that identity
/// causes `Ok(None)` without opening the leaf (fd-based host data-dir exclusion).
pub fn open_file_in_with_parent_excluding(
    root: &OwnedFd,
    relative: &Path,
    avoid: Option<(u64, u64)>,
) -> io::Result<Option<(OwnedFd, File, std::ffi::OsString)>> {
    let parent = relative.parent().unwrap_or(Path::new(""));
    let leaf = relative
        .file_name()
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    let mut dir = root.try_clone()?;
    for component in parent.components() {
        let Component::Normal(segment) = component else {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        };
        dir = open_dir_at(&dir, segment)?;
        if let Some(avoid_id) = avoid
            && identity_of(&dir)? == avoid_id
        {
            return Ok(None);
        }
    }
    let file = open_file_at(&dir, leaf)?;
    Ok(Some((dir, file, leaf.to_os_string())))
}

/// Like [`open_file_in`], also returning the held parent directory descriptor and leaf name so
/// callers can verify `(dev, ino)` at the parent entry before and after streaming reads.
pub fn open_file_in_with_parent(
    root: &OwnedFd,
    relative: &Path,
) -> io::Result<(OwnedFd, File, std::ffi::OsString)> {
    open_file_in_with_parent_excluding(root, relative, None)?
        .ok_or_else(|| io::Error::from(io::ErrorKind::PermissionDenied))
}

/// `(dev, inode)` of an already-open [`File`] via `fstat` (never re-opens by path).
pub fn file_identity(file: &File) -> io::Result<(u64, u64)> {
    // SAFETY: zeroed `stat` is a valid out-parameter; the descriptor is valid.
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    check(unsafe { libc::fstat(file.as_raw_fd(), &mut stat) })?;
    Ok((stat.st_dev as u64, stat.st_ino as u64))
}

/// The file `segment` inside `dir` opened for reading, never through a link (non-blocking open: a
/// FIFO swapped in cannot hang the caller; the caller checks the kind).
pub fn open_file_at(dir: &OwnedFd, segment: &OsStr) -> io::Result<File> {
    let segment = name(segment)?;
    // SAFETY: valid descriptor and NUL-terminated name.
    let fd = owned(unsafe {
        libc::openat(
            dir.as_raw_fd(),
            segment.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    })?;
    Ok(File::from(fd))
}

/// `(dev, inode)` of a held descriptor.
pub fn identity_of(fd: &OwnedFd) -> io::Result<(u64, u64)> {
    // SAFETY: zeroed `stat` is a valid out-parameter; the descriptor is valid.
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    check(unsafe { libc::fstat(fd.as_raw_fd(), &mut stat) })?;
    Ok((stat.st_dev as u64, stat.st_ino as u64))
}

/// `mkdir` of `segment` inside `dir` (an existing entry is the caller's to check).
pub fn mkdir_at(dir: &OwnedFd, segment: &OsStr) -> io::Result<()> {
    let segment = name(segment)?;
    // SAFETY: valid descriptor and NUL-terminated name.
    check(unsafe { libc::mkdirat(dir.as_raw_fd(), segment.as_ptr(), 0o777) })
}

/// A new file `segment` inside `dir` (`O_EXCL`, never through a link) for writing.
pub fn create_new_at(dir: &OwnedFd, segment: &OsStr, mode: u32) -> io::Result<File> {
    let segment = name(segment)?;
    // SAFETY: valid descriptor and NUL-terminated name.
    let fd = owned(unsafe {
        libc::openat(
            dir.as_raw_fd(),
            segment.as_ptr(),
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            mode as libc::c_uint,
        )
    })?;
    Ok(File::from(fd))
}

/// The existing file `segment` inside `dir` opened for reading and writing, never through a link
/// (non-blocking open, as [open_file_at]; the caller checks the kind).
pub fn open_rw_at(dir: &OwnedFd, segment: &OsStr) -> io::Result<File> {
    let segment = name(segment)?;
    // SAFETY: valid descriptor and NUL-terminated name.
    let fd = owned(unsafe {
        libc::openat(
            dir.as_raw_fd(),
            segment.as_ptr(),
            libc::O_RDWR | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    })?;
    Ok(File::from(fd))
}

/// A new file `segment` inside `dir` (`O_EXCL`, never through a link) for reading and writing, so
/// the creator can hash what it wrote through its own descriptor.
pub fn create_new_rw_at(dir: &OwnedFd, segment: &OsStr, mode: u32) -> io::Result<File> {
    let segment = name(segment)?;
    // SAFETY: valid descriptor and NUL-terminated name.
    let fd = owned(unsafe {
        libc::openat(
            dir.as_raw_fd(),
            segment.as_ptr(),
            libc::O_RDWR | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            mode as libc::c_uint,
        )
    })?;
    Ok(File::from(fd))
}

/// `(dev, inode, is a regular file)` of `segment` inside `dir`, not following a link.
pub fn identity_at(dir: &OwnedFd, segment: &OsStr) -> io::Result<(u64, u64, bool)> {
    let segment = name(segment)?;
    // SAFETY: zeroed `stat` is a valid out-parameter; descriptor and name are valid.
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    check(unsafe {
        libc::fstatat(
            dir.as_raw_fd(),
            segment.as_ptr(),
            &mut stat,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    })?;
    Ok((
        stat.st_dev as u64,
        stat.st_ino as u64,
        (stat.st_mode & libc::S_IFMT) == libc::S_IFREG,
    ))
}

/// A second name `to` for `from`, both inside `dir`; fails with `AlreadyExists` when `to` is
/// taken (create-only publish, never replaces).
pub fn link_at(dir: &OwnedFd, from: &OsStr, to: &OsStr) -> io::Result<()> {
    let (from, to) = (name(from)?, name(to)?);
    // SAFETY: valid descriptors and NUL-terminated names.
    check(unsafe {
        libc::linkat(
            dir.as_raw_fd(),
            from.as_ptr(),
            dir.as_raw_fd(),
            to.as_ptr(),
            0,
        )
    })
}

/// A name `to` inside `dir` for the very file `file` holds (Linux: through `/proc/self/fd`, no
/// path of the file is involved); `AlreadyExists` when `to` is taken.
#[cfg(target_os = "linux")]
pub fn link_fd_at(file: &File, dir: &OwnedFd, to: &OsStr) -> io::Result<()> {
    let to = name(to)?;
    let proc = CString::new(format!("/proc/self/fd/{}", file.as_raw_fd()))
        .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    // SAFETY: valid descriptors and NUL-terminated names.
    check(unsafe {
        libc::linkat(
            libc::AT_FDCWD,
            proc.as_ptr(),
            dir.as_raw_fd(),
            to.as_ptr(),
            libc::AT_SYMLINK_FOLLOW,
        )
    })
}

/// `rename` of `from` over `to`, both inside `dir`.
pub fn rename_at(dir: &OwnedFd, from: &OsStr, to: &OsStr) -> io::Result<()> {
    let (from, to) = (name(from)?, name(to)?);
    // SAFETY: valid descriptors and NUL-terminated names.
    check(unsafe { libc::renameat(dir.as_raw_fd(), from.as_ptr(), dir.as_raw_fd(), to.as_ptr()) })
}

/// Removes the file `segment` inside `dir`.
pub fn unlink_at(dir: &OwnedFd, segment: &OsStr) -> io::Result<()> {
    let segment = name(segment)?;
    // SAFETY: valid descriptor and NUL-terminated name.
    check(unsafe { libc::unlinkat(dir.as_raw_fd(), segment.as_ptr(), 0) })
}
/// `a` and `b` are the same folder (same device and inode).
pub fn same_folder(a: &OwnedFd, b: &OwnedFd) -> io::Result<bool> {
    Ok(identity_of(a)? == identity_of(b)?)
}
/// Swaps the entries `a` and `b` inside `dir` in one step (Linux `renameat2(RENAME_EXCHANGE)`,
/// macOS `renameatx_np(RENAME_SWAP)`). `Unsupported` elsewhere or when the filesystem cannot.
pub fn exchange_at(dir: &OwnedFd, a: &OsStr, b: &OsStr) -> io::Result<()> {
    let (a, b) = (name(a)?, name(b)?);
    #[cfg(any(target_os = "linux", target_os = "android"))]
    // SAFETY: valid descriptors and NUL-terminated names.
    let code = unsafe {
        libc::renameat2(
            dir.as_raw_fd(),
            a.as_ptr(),
            dir.as_raw_fd(),
            b.as_ptr(),
            libc::RENAME_EXCHANGE as _,
        )
    };
    #[cfg(target_vendor = "apple")]
    // SAFETY: valid descriptors and NUL-terminated names.
    let code = unsafe {
        libc::renameatx_np(
            dir.as_raw_fd(),
            a.as_ptr(),
            dir.as_raw_fd(),
            b.as_ptr(),
            libc::RENAME_SWAP,
        )
    };
    #[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
    let code = {
        let _ = (dir, a, b);
        return Err(io::Error::from(io::ErrorKind::Unsupported));
    };
    check(code).map_err(|e| match e.raw_os_error() {
        Some(libc::EINVAL | libc::ENOSYS | libc::ENOTSUP) => {
            io::Error::from(io::ErrorKind::Unsupported)
        }
        _ => e,
    })
}
/// The workspace root named `named` (as the caller gave it), held: the named path is opened,
/// then resolved, then the resolved path walked from `/` without links, and both must be the same
/// folder (review on a33658bed). A folder that takes the path between the steps fails here; the
/// answer is the canonical root and its held descriptor.
pub fn hold_root(named: &Path) -> io::Result<(std::path::PathBuf, OwnedFd)> {
    hold_root_with(named, || {})
}

/// [hold_root] with a step run between opening the named path and resolving it (test seam).
pub(crate) fn hold_root_with(
    named: &Path,
    between: impl FnOnce(),
) -> io::Result<(std::path::PathBuf, OwnedFd)> {
    let path = CString::new(named.as_os_str().as_bytes())
        .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    // SAFETY: a valid NUL-terminated string.
    let first = owned(unsafe {
        libc::open(
            path.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    })?;
    between();
    let canonical = std::fs::canonicalize(named)?;
    let held = open_root(&canonical)?;
    if !same_folder(&first, &held)? {
        return Err(io::Error::other(
            "the workspace root changed while it was opened",
        ));
    }
    Ok((canonical, held))
}
/// What an entry of a folder is, without following a link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    Directory,
    File,
    Symlink,
    Other,
}

fn clear_errno() {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    // SAFETY: the thread's errno location is always valid.
    unsafe {
        *libc::__errno_location() = 0;
    }
    #[cfg(target_vendor = "apple")]
    // SAFETY: the thread's errno location is always valid.
    unsafe {
        *libc::__error() = 0;
    }
}

/// The entries of the held folder `dir` (names and kinds, `.` and `..` left out), read from the
/// descriptor itself (`fdopendir` on a duplicate), so the names come from that folder whatever
/// has taken its path since it was opened (P5-M workspace.list, search walk).
pub fn read_dir_in(dir: &OwnedFd) -> io::Result<Vec<(std::ffi::OsString, EntryKind)>> {
    let own = dir.try_clone()?;
    // SAFETY: `own` is a valid directory descriptor; on success the stream owns it.
    let stream = unsafe { libc::fdopendir(own.as_raw_fd()) };
    if stream.is_null() {
        return Err(io::Error::last_os_error());
    }
    std::mem::forget(own);
    // SAFETY: `stream` is a valid stream; it is closed exactly once below.
    let rewound = unsafe {
        libc::rewinddir(stream);
        stream
    };
    let mut out = Vec::new();
    let result = loop {
        clear_errno();
        // SAFETY: valid open stream.
        let entry = unsafe { libc::readdir(rewound) };
        if entry.is_null() {
            let error = io::Error::last_os_error();
            break match error.raw_os_error() {
                Some(0) | None => Ok(()),
                _ => Err(error),
            };
        }
        // SAFETY: readdir returned a valid entry whose name is NUL-terminated.
        let (name, d_type) = unsafe {
            (
                std::ffi::CStr::from_ptr((*entry).d_name.as_ptr()),
                (*entry).d_type,
            )
        };
        let bytes = name.to_bytes();
        if bytes == b"." || bytes == b".." {
            continue;
        }
        let name = OsStr::from_bytes(bytes).to_owned();
        let kind = match d_type {
            libc::DT_DIR => EntryKind::Directory,
            libc::DT_REG => EntryKind::File,
            libc::DT_LNK => EntryKind::Symlink,
            // Gone since readdir: not listed. Any other failure fails the listing rather than
            // leaving the entry out silently (review on 05762a37d).
            libc::DT_UNKNOWN => match kind_at(dir, &name) {
                Ok(kind) => kind,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => break Err(e),
            },
            _ => EntryKind::Other,
        };
        out.push((name, kind));
    };
    // SAFETY: closes the stream (and its descriptor) once.
    unsafe { libc::closedir(rewound) };
    result.map(|()| out)
}

/// The kind of `segment` inside `dir`, not following a link.
pub fn kind_at(dir: &OwnedFd, segment: &OsStr) -> io::Result<EntryKind> {
    let segment = name(segment)?;
    // SAFETY: zeroed `stat` is a valid out-parameter; descriptor and name are valid.
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    check(unsafe {
        libc::fstatat(
            dir.as_raw_fd(),
            segment.as_ptr(),
            &mut stat,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    })?;
    Ok(match stat.st_mode & libc::S_IFMT {
        libc::S_IFDIR => EntryKind::Directory,
        libc::S_IFREG => EntryKind::File,
        libc::S_IFLNK => EntryKind::Symlink,
        _ => EntryKind::Other,
    })
}
