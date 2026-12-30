//! Unix dirfd-confined disk breakdown scanner and TOCTOU-safe bounded cleanup.
//!
//! Security invariants:
//! - On Linux, child resolution uses `SYS_openat2` with `RESOLVE_NO_SYMLINKS | RESOLVE_NO_XDEV`
//!   and NEVER downgrades to `openat` on `ENOSYS`/`EPERM`/`EXDEV` (destructive cleanup fails
//!   closed; read-only breakdown marks `Partial`).
//! - On macOS, child resolution uses `openat(..., O_NOFOLLOW | O_CLOEXEC)` paired with `fstat`
//!   device/inode checks and `fstatfs` `MountIdentity { fsid, mount_point }` checks.
//! - Non-directory inspection on Linux uses `O_PATH` so FIFOs/devices are never opened.
//! - Destructive cleanup quarantines the leaf via `renameat` inside `parent_fd`, re-validates the
//!   entire quarantined tree via dirfd (including non-blocking `flock(LOCK_EX | LOCK_NB)` on every
//!   regular file and directory), performs non-destructive rollback (`linkat` for files,
//!   `renameat2(RENAME_NOREPLACE)` / `renameatx_np(RENAME_EXCL)` for dirs, `.storage-kept-*`
//!   fallback if `EEXIST`) on any pre-unlink refusal, and unlinks bottom-up via `unlinkat`.

use std::borrow::Cow;
use std::ffi::{CStr, CString};
use std::fs;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use super::CleanupOutcome;
use super::scan::{ChildStat, ScanBackend, StatError};

struct DirStream(*mut libc::DIR);
impl Drop for DirStream {
    fn drop(&mut self) {
        // SAFETY: `self.0` was returned by `fdopendir` and has not been closed yet.
        unsafe {
            libc::closedir(self.0);
        }
    }
}

#[cfg(target_os = "macos")]
#[derive(Debug, Clone, PartialEq, Eq)]
struct MountIdentity {
    fsid: [i32; 2],
    mount_point: Vec<u8>,
}

#[derive(Debug, Clone)]
pub(crate) struct MountBoundary {
    pub(crate) device: libc::dev_t,
    #[cfg(target_os = "macos")]
    mount: MountIdentity,
}

#[cfg(all(test, target_os = "linux"))]
thread_local! {
    static TEST_DENY_OPENAT2: std::cell::RefCell<Option<(Vec<Vec<u8>>, i32)>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(all(test, target_os = "linux"))]
pub(crate) fn set_test_openat2_deny(names: &[&[u8]], errno: i32) {
    TEST_DENY_OPENAT2.with(|cell| {
        *cell.borrow_mut() = if names.is_empty() {
            None
        } else {
            Some((names.iter().map(|n| n.to_vec()).collect(), errno))
        };
    });
}

fn errno_clear() {
    #[cfg(target_os = "linux")]
    // SAFETY: `__errno_location` returns a valid thread-local pointer.
    unsafe {
        *libc::__errno_location() = 0;
    }
    #[cfg(target_os = "macos")]
    // SAFETY: `__error` returns a valid thread-local pointer.
    unsafe {
        *libc::__error() = 0;
    }
}

pub(crate) fn fstat_fd(fd: libc::c_int) -> io::Result<libc::stat> {
    // SAFETY: `libc::stat` is plain-old-data and zero-initialization is valid before `fstat`.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: `fd` is open and `st` is a valid out-pointer.
    if unsafe { libc::fstat(fd, &mut st) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(st)
}

#[cfg(target_os = "macos")]
fn mount_identity(fd: libc::c_int) -> io::Result<MountIdentity> {
    // SAFETY: `libc::statfs` is POD; zero-initialization before `fstatfs` is valid.
    let mut s: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: `fd` is open and `s` is a valid out-pointer.
    if unsafe { libc::fstatfs(fd, &mut s) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: Darwin `fsid_t` has the exact layout of `[i32; 2]`.
    let fsid = unsafe { std::mem::transmute::<libc::fsid_t, [i32; 2]>(s.f_fsid) };
    let end = s
        .f_mntonname
        .iter()
        .position(|&c| c == 0)
        .ok_or_else(|| io::Error::other("unterminated mount point"))?;
    let mount_point: Vec<u8> = s.f_mntonname[..end].iter().map(|&c| c as u8).collect();
    if mount_point.is_empty() {
        return Err(io::Error::other("empty mount point"));
    }
    Ok(MountIdentity { fsid, mount_point })
}

/// Reject root swaps by comparing the no-follow handle's device and inode to the canonical path.
pub(crate) fn open_verified_root(
    path: &Path,
) -> Result<(OwnedFd, MountBoundary, PathBuf), (CleanupOutcome, String)> {
    let meta = fs::symlink_metadata(path).map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            (
                CleanupOutcome::SkippedMissing,
                format!("root not found: {e}"),
            )
        } else {
            (
                CleanupOutcome::RefusedOutsideBoundary,
                format!("cannot inspect root: {e}"),
            )
        }
    })?;
    if meta.file_type().is_symlink() {
        return Err((
            CleanupOutcome::RefusedSymlinkOrReparse,
            "root directory is a symlink".to_owned(),
        ));
    }
    if !meta.is_dir() {
        return Err((
            CleanupOutcome::RefusedOutsideBoundary,
            "root path is not a directory".to_owned(),
        ));
    }
    let canonical = fs::canonicalize(path).map_err(|e| {
        (
            CleanupOutcome::RefusedOutsideBoundary,
            format!("cannot canonicalize root: {e}"),
        )
    })?;
    let canon_meta = fs::symlink_metadata(&canonical).map_err(|e| {
        (
            CleanupOutcome::RefusedOutsideBoundary,
            format!("cannot stat canonical root: {e}"),
        )
    })?;
    let c_path = CString::new(canonical.as_os_str().as_bytes()).map_err(|_| {
        (
            CleanupOutcome::RefusedOutsideBoundary,
            "root path contains NUL".to_owned(),
        )
    })?;
    // SAFETY: `c_path` is NUL-terminated.
    let raw = unsafe {
        libc::open(
            c_path.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if raw < 0 {
        let err = io::Error::last_os_error();
        let outcome = if err.raw_os_error() == Some(libc::ELOOP) {
            CleanupOutcome::RefusedSymlinkOrReparse
        } else {
            CleanupOutcome::RefusedOutsideBoundary
        };
        return Err((outcome, format!("cannot open root no-follow: {err}")));
    }
    // SAFETY: `raw` is a newly opened owned file descriptor.
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    let st = fstat_fd(fd.as_raw_fd()).map_err(|e| {
        (
            CleanupOutcome::RefusedOutsideBoundary,
            format!("fstat root failed: {e}"),
        )
    })?;
    if st.st_mode & libc::S_IFMT != libc::S_IFDIR {
        return Err((
            CleanupOutcome::RefusedOutsideBoundary,
            "opened root is not a directory".to_owned(),
        ));
    }
    if st.st_dev as u64 != canon_meta.dev() || st.st_ino as u64 != canon_meta.ino() {
        return Err((
            CleanupOutcome::RefusedOutsideBoundary,
            "root directory identity changed during open (TOCTOU detected)".to_owned(),
        ));
    }
    #[cfg(target_os = "macos")]
    let mount = mount_identity(fd.as_raw_fd()).map_err(|e| {
        (
            CleanupOutcome::RefusedCrossDeviceOrMount,
            format!("cannot inspect root mount identity: {e}"),
        )
    })?;
    let boundary = MountBoundary {
        device: st.st_dev,
        #[cfg(target_os = "macos")]
        mount,
    };
    Ok((fd, boundary, canonical))
}

/// Open one child without crossing mounts or following links. Linux requires `openat2`.
pub(crate) fn open_confined(
    parent_fd: libc::c_int,
    name: &CStr,
    flags: libc::c_int,
    boundary: &MountBoundary,
) -> io::Result<OwnedFd> {
    #[cfg(all(test, target_os = "linux"))]
    if let Some(errno) = TEST_DENY_OPENAT2.with(|cell| {
        cell.borrow().as_ref().and_then(|(names, errno)| {
            names
                .iter()
                .any(|n| n.as_slice() == b"*" || n.as_slice() == name.to_bytes())
                .then_some(*errno)
        })
    }) {
        return Err(io::Error::from_raw_os_error(errno));
    }

    #[cfg(target_os = "linux")]
    {
        #[repr(C)]
        struct OpenHow {
            flags: u64,
            mode: u64,
            resolve: u64,
        }
        const RESOLVE_NO_XDEV: u64 = 0x01;
        const RESOLVE_NO_SYMLINKS: u64 = 0x04;
        let how = OpenHow {
            flags: (flags | libc::O_CLOEXEC | libc::O_NOFOLLOW) as u64,
            mode: 0,
            resolve: RESOLVE_NO_XDEV | RESOLVE_NO_SYMLINKS,
        };
        // SAFETY: `parent_fd` is valid, `name` is NUL-terminated, `how` matches kernel `struct open_how`.
        let child = unsafe {
            libc::syscall(
                libc::SYS_openat2,
                parent_fd,
                name.as_ptr(),
                &how,
                std::mem::size_of::<OpenHow>(),
            )
        };
        if child < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `child` is a newly opened owned fd.
        let owned = unsafe { OwnedFd::from_raw_fd(child as libc::c_int) };
        let st = fstat_fd(owned.as_raw_fd())?;
        if st.st_dev != boundary.device {
            return Err(io::Error::from_raw_os_error(libc::EXDEV));
        }
        Ok(owned)
    }

    #[cfg(not(target_os = "linux"))]
    {
        // SAFETY: `parent_fd` is valid and `name` is NUL-terminated.
        let child = unsafe {
            libc::openat(
                parent_fd,
                name.as_ptr(),
                flags | libc::O_CLOEXEC | libc::O_NOFOLLOW,
            )
        };
        if child < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `child` is a newly opened owned fd.
        let owned = unsafe { OwnedFd::from_raw_fd(child) };
        let st = fstat_fd(owned.as_raw_fd())?;
        if st.st_dev != boundary.device {
            return Err(io::Error::from_raw_os_error(libc::EXDEV));
        }
        #[cfg(target_os = "macos")]
        if (st.st_mode & libc::S_IFMT) == libc::S_IFDIR
            && mount_identity(owned.as_raw_fd()).ok().as_ref() != Some(&boundary.mount)
        {
            return Err(io::Error::from_raw_os_error(libc::EXDEV));
        }
        Ok(owned)
    }
}

pub(crate) fn read_dir_entries(dir_fd: libc::c_int) -> io::Result<Vec<CString>> {
    // SAFETY: duplicating an open fd with CLOEXEC is safe.
    let dup = unsafe { libc::fcntl(dir_fd, libc::F_DUPFD_CLOEXEC, 0) };
    if dup < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `dup` is an owned directory fd; `fdopendir` takes ownership on success.
    let ptr = unsafe { libc::fdopendir(dup) };
    if ptr.is_null() {
        let err = io::Error::last_os_error();
        // SAFETY: `fdopendir` failed so we still own `dup`.
        unsafe {
            libc::close(dup);
        }
        return Err(err);
    }
    let stream = DirStream(ptr);
    let mut entries = Vec::new();
    loop {
        errno_clear();
        // SAFETY: `stream.0` is a valid open `DIR*`.
        let ent = unsafe { libc::readdir(stream.0) };
        if ent.is_null() {
            let err = io::Error::last_os_error();
            if err.raw_os_error().unwrap_or(0) != 0 {
                return Err(err);
            }
            break;
        }
        // SAFETY: `d_name` is a NUL-terminated entry name valid until the next `readdir`.
        let cname = unsafe { CStr::from_ptr((*ent).d_name.as_ptr()) };
        let bytes = cname.to_bytes();
        if bytes == b"." || bytes == b".." {
            continue;
        }
        entries.push(cname.to_owned());
    }
    Ok(entries)
}

pub(crate) fn stat_child_confined(
    parent_fd: libc::c_int,
    name: &CStr,
    boundary: &MountBoundary,
) -> io::Result<libc::stat> {
    #[cfg(target_os = "linux")]
    {
        let entry_fd = open_confined(parent_fd, name, libc::O_PATH, boundary)?;
        fstat_fd(entry_fd.as_raw_fd())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstatat(parent_fd, name.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) }
            != 0
        {
            return Err(io::Error::last_os_error());
        }
        if (st.st_mode & libc::S_IFMT) != libc::S_IFLNK && st.st_dev != boundary.device {
            return Err(io::Error::from_raw_os_error(libc::EXDEV));
        }
        Ok(st)
    }
}

fn map_stat_error(err: io::Error) -> StatError {
    match err.raw_os_error() {
        Some(libc::ENOENT) => StatError::Missing,
        Some(libc::ELOOP) => StatError::Symlink,
        Some(libc::EXDEV) => StatError::CrossDevice,
        _ => StatError::Other,
    }
}

pub(super) struct UnixBackend;

impl ScanBackend for UnixBackend {
    type Boundary = MountBoundary;
    type Dir = OwnedFd;
    type EntryName = CString;
    type DirId = libc::ino_t;

    fn open_root(path: &Path) -> Result<(Self::Dir, Self::Boundary, PathBuf), StatError> {
        open_verified_root(path).map_err(|(outcome, _)| match outcome {
            CleanupOutcome::SkippedMissing => StatError::Missing,
            CleanupOutcome::RefusedSymlinkOrReparse => StatError::Symlink,
            _ => StatError::Other,
        })
    }

    fn read_dir(dir: &Self::Dir) -> Result<Vec<Self::EntryName>, StatError> {
        read_dir_entries(dir.as_raw_fd()).map_err(|_| StatError::Other)
    }

    fn entry_name_lossy(name: &Self::EntryName) -> Cow<'_, str> {
        name.to_string_lossy()
    }

    fn make_entry_name(name: &str) -> Option<Self::EntryName> {
        CString::new(name).ok()
    }

    fn stat_child(
        parent: &Self::Dir,
        name: &Self::EntryName,
        boundary: &Self::Boundary,
    ) -> Result<ChildStat<Self::DirId>, StatError> {
        let st = stat_child_confined(parent.as_raw_fd(), name, boundary).map_err(map_stat_error)?;
        Ok(match st.st_mode & libc::S_IFMT {
            libc::S_IFLNK => ChildStat::Symlink,
            libc::S_IFREG => ChildStat::File(st.st_size.max(0) as u64),
            libc::S_IFDIR => ChildStat::Dir(st.st_ino),
            _ => ChildStat::Other,
        })
    }

    fn open_child_dir(
        parent: &Self::Dir,
        name: &Self::EntryName,
        expected_id: Self::DirId,
        boundary: &Self::Boundary,
    ) -> Result<Self::Dir, StatError> {
        let child_fd = open_confined(
            parent.as_raw_fd(),
            name,
            libc::O_RDONLY | libc::O_DIRECTORY,
            boundary,
        )
        .map_err(map_stat_error)?;
        let opened_st = fstat_fd(child_fd.as_raw_fd()).map_err(|_| StatError::Other)?;
        if opened_st.st_ino != expected_id || opened_st.st_dev != boundary.device {
            return Err(StatError::Other);
        }
        Ok(child_fd)
    }
}
