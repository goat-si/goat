//! Low-level Unix directory-descriptor primitives for staged project clones.
//!
//! Every filesystem operation runs strictly relative to pinned directory descriptors
//! (`openat(O_NOFOLLOW | O_DIRECTORY)`, `fstatat(AT_SYMLINK_NOFOLLOW)`, `unlinkat`,
//! `renameat2(RENAME_NOREPLACE)` / `renameatx_np(RENAME_EXCL)`, `fchmod`, `mkdirat`),
//! never re-resolving path strings.

use std::ffi::{CStr, CString, OsStr, OsString};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

use goat2_contracts::ProjectCloneFailureReason;

use super::clone::{CloneEffect, CloneError, FolderId};

const MAX_CLEANUP_DEPTH: usize = 128;

#[derive(Debug, Clone, Copy)]
pub(super) struct EntryStat {
    pub id: FolderId,
    pub is_dir: bool,
    pub is_symlink: bool,
}

fn c_name(name: &OsStr) -> std::io::Result<CString> {
    if name.is_empty() || name == "." || name == ".." || name.as_bytes().contains(&b'/') {
        return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput));
    }
    CString::new(name.as_bytes()).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "entry name contains NUL byte",
        )
    })
}

/// Create a directory inside `dir_fd` with an explicit permission mode (`0o700` for staging).
pub(super) fn mkdir_at_mode(
    dir_fd: &OwnedFd,
    name: &OsStr,
    mode: libc::mode_t,
) -> std::io::Result<()> {
    let name_c = c_name(name)?;
    let rc = unsafe { libc::mkdirat(dir_fd.as_raw_fd(), name_c.as_ptr(), mode) };
    if rc < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Return the permission bits (`st_mode & 0o777`) of an open descriptor.
pub(super) fn mode_of_fd(fd: &OwnedFd) -> std::io::Result<libc::mode_t> {
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd.as_raw_fd(), &mut stat) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(stat.st_mode & (0o777 as libc::mode_t))
}

/// Verify that a freshly created staging directory descriptor is an empty `0o700` directory owned
/// by the current effective UID (defends against a replacement between `mkdirat` and `openat`).
pub(super) fn verify_private_staging_fd(fd: &OwnedFd) -> std::io::Result<bool> {
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd.as_raw_fd(), &mut stat) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let is_dir = (stat.st_mode & libc::S_IFMT) == libc::S_IFDIR;
    let is_private_mode = (stat.st_mode & (0o777 as libc::mode_t)) == (0o700 as libc::mode_t);
    let owned_by_self = stat.st_uid == unsafe { libc::geteuid() };
    Ok(is_dir && is_private_mode && owned_by_self)
}

/// Atomically rename `from` to `to` inside `dir_fd`, refusing if `to` already exists
/// (`renameat2(RENAME_NOREPLACE)` on Linux, `renameatx_np(RENAME_EXCL)` on macOS).
pub(super) fn rename_noreplace_at(
    dir_fd: &OwnedFd,
    from: &OsStr,
    to: &OsStr,
) -> std::io::Result<()> {
    let from_c = c_name(from)?;
    let to_c = c_name(to)?;

    #[cfg(any(target_os = "linux", target_os = "android"))]
    let rc = unsafe {
        libc::renameat2(
            dir_fd.as_raw_fd(),
            from_c.as_ptr(),
            dir_fd.as_raw_fd(),
            to_c.as_ptr(),
            libc::RENAME_NOREPLACE as _,
        )
    };
    #[cfg(target_vendor = "apple")]
    let rc = unsafe {
        libc::renameatx_np(
            dir_fd.as_raw_fd(),
            from_c.as_ptr(),
            dir_fd.as_raw_fd(),
            to_c.as_ptr(),
            libc::RENAME_EXCL,
        )
    };
    #[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
    {
        let _ = (dir_fd, &from_c, &to_c);
        return Err(std::io::Error::from(std::io::ErrorKind::Unsupported));
    }

    #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
    {
        if rc == 0 {
            return Ok(());
        }
        let err = std::io::Error::last_os_error();
        if matches!(
            err.raw_os_error(),
            Some(libc::EINVAL | libc::ENOSYS | libc::ENOTSUP)
        ) {
            return Err(std::io::Error::from(std::io::ErrorKind::Unsupported));
        }
        Err(err)
    }
}

/// Remove a freshly created empty directory strictly relative to `parent_fd` using
/// `unlinkat(AT_REMOVEDIR)`. Never follows symlinks, never removes non-empty directories, and
/// verifies `(dev, ino)` first when `expected_id` is supplied.
pub(crate) fn rollback_empty_created_leaf_unix(
    parent_fd: &OwnedFd,
    leaf_name: &OsStr,
    expected_id: Option<FolderId>,
) {
    if let Some(expected) = expected_id {
        match stat_at_nofollow(parent_fd, leaf_name) {
            Ok((found_id, true)) if found_id == expected => {}
            _ => return,
        }
    }
    let _ = unlink_at(parent_fd, leaf_name, libc::AT_REMOVEDIR);
}

/// Recursively remove all entries inside a pinned private staging directory descriptor, never
/// following symlinks, adjusting permissions strictly by open fd (`fchmod`), and re-checking BOTH
/// the top-level `staging_anchor` (`(parent_fd, staging_name, staging_id)`) AND descendant
/// containment (`verify_fd_strictly_within_root(dir_fd, dir_id, staging_id)`) before every entry
/// so cleanup aborts immediately if either the staging root or any nested directory moves out.
pub(super) fn remove_dir_contents_at(
    dir_fd: &OwnedFd,
    depth: usize,
    staging_anchor: (&OwnedFd, &OsStr, FolderId),
) -> std::io::Result<()> {
    use crate::files::anchored::{identity_of, open_dir_at};

    if depth > MAX_CLEANUP_DEPTH {
        return Err(std::io::Error::other(
            "Clone cleanup exceeded maximum directory nesting depth.",
        ));
    }
    let dir_id = identity_of(dir_fd)?;
    let verify_anchor = || -> std::io::Result<()> {
        match stat_at_nofollow(staging_anchor.0, staging_anchor.1) {
            Ok((found_id, true)) if found_id == staging_anchor.2 => {}
            _ => {
                return Err(std::io::Error::other(
                    "staging directory moved or replaced during cleanup",
                ));
            }
        }
        if dir_id != staging_anchor.2
            && !verify_fd_strictly_within_root(dir_fd, dir_id, staging_anchor.2)?
        {
            return Err(std::io::Error::other(
                "nested staging directory moved outside staging root during cleanup",
            ));
        }
        Ok(())
    };
    verify_anchor()?;

    let names = match read_dir_names_at(dir_fd) {
        Ok(names) => names,
        Err(e)
            if e.raw_os_error() == Some(libc::EACCES) || e.raw_os_error() == Some(libc::EPERM) =>
        {
            verify_anchor()?;
            let _ = unsafe { libc::fchmod(dir_fd.as_raw_fd(), 0o700) };
            read_dir_names_at(dir_fd)?
        }
        Err(e) => return Err(e),
    };
    for name in names {
        verify_anchor()?;
        let is_dir = match stat_at_nofollow(dir_fd, &name) {
            Ok((_, is_dir)) => is_dir,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        if is_dir {
            match open_dir_at(dir_fd, &name) {
                Ok(child_fd) => {
                    remove_dir_contents_at(&child_fd, depth + 1, staging_anchor)?;
                    drop(child_fd);
                    verify_anchor()?;
                    unlink_at_with_chmod(dir_fd, &name, libc::AT_REMOVEDIR, &verify_anchor)?;
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e)
                    if e.raw_os_error() == Some(libc::ELOOP)
                        || e.raw_os_error() == Some(libc::ENOTDIR) =>
                {
                    verify_anchor()?;
                    unlink_at_with_chmod(dir_fd, &name, 0, &verify_anchor)?;
                }
                Err(e) => return Err(e),
            }
        } else {
            verify_anchor()?;
            unlink_at_with_chmod(dir_fd, &name, 0, &verify_anchor)?;
        }
    }
    Ok(())
}

pub(super) fn unlink_at_with_chmod(
    dir_fd: &OwnedFd,
    name: &OsStr,
    flags: libc::c_int,
    verify: &impl Fn() -> std::io::Result<()>,
) -> std::io::Result<()> {
    match unlink_at(dir_fd, name, flags) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e)
            if e.raw_os_error() == Some(libc::EACCES) || e.raw_os_error() == Some(libc::EPERM) =>
        {
            // Re-verify top-level staging anchor and descendant containment BEFORE modifying the
            // directory descriptor mode and BEFORE retrying `unlinkat`.
            verify()?;
            let _ = unsafe { libc::fchmod(dir_fd.as_raw_fd(), 0o700) };
            verify()?;
            match unlink_at(dir_fd, name, flags) {
                Ok(()) => Ok(()),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(err) => Err(err),
            }
        }
        Err(e) => Err(e),
    }
}

pub(super) fn unlink_at(dir_fd: &OwnedFd, name: &OsStr, flags: libc::c_int) -> std::io::Result<()> {
    let name_c = c_name(name)?;
    let rc = unsafe { libc::unlinkat(dir_fd.as_raw_fd(), name_c.as_ptr(), flags) };
    if rc < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

pub(super) fn lstat_at(dir_fd: &OwnedFd, name: &OsStr) -> std::io::Result<EntryStat> {
    let name_c = c_name(name)?;
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    let rc = unsafe {
        libc::fstatat(
            dir_fd.as_raw_fd(),
            name_c.as_ptr(),
            &mut stat,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if rc < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let fmt = stat.st_mode & libc::S_IFMT;
    Ok(EntryStat {
        id: (stat.st_dev as u64, stat.st_ino as u64),
        is_dir: fmt == libc::S_IFDIR,
        is_symlink: fmt == libc::S_IFLNK,
    })
}

pub(super) fn stat_at_nofollow(
    dir_fd: &OwnedFd,
    name: &OsStr,
) -> std::io::Result<(FolderId, bool)> {
    let st = lstat_at(dir_fd, name)?;
    Ok((st.id, st.is_dir))
}

pub(super) fn read_dir_names_at(dir_fd: &OwnedFd) -> std::io::Result<Vec<OsString>> {
    let dup_fd = unsafe { libc::fcntl(dir_fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
    if dup_fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let dir = unsafe { libc::fdopendir(dup_fd) };
    if dir.is_null() {
        let err = std::io::Error::last_os_error();
        unsafe {
            libc::close(dup_fd);
        }
        return Err(err);
    }
    unsafe {
        libc::rewinddir(dir);
    }

    let mut names = Vec::new();
    let mut read_err: Option<std::io::Error> = None;
    loop {
        clear_errno();
        let entry = unsafe { libc::readdir(dir) };
        if entry.is_null() {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error().unwrap_or(0) != 0 {
                read_err = Some(err);
            }
            break;
        }
        let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
        if name != b"." && name != b".." {
            names.push(OsStr::from_bytes(name).to_os_string());
        }
    }
    unsafe {
        libc::closedir(dir);
    }
    if let Some(err) = read_err {
        return Err(err);
    }
    Ok(names)
}

/// Check that an open directory handle is empty without re-resolving any path name.
pub(super) fn check_dir_fd_empty(dir_fd: &OwnedFd, effect: CloneEffect) -> Result<(), CloneError> {
    let dup_fd = unsafe { libc::fcntl(dir_fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
    if dup_fd < 0 {
        return Err(
            CloneError::new(std::io::Error::last_os_error().to_string()).with_effect(effect)
        );
    }
    let dirp = unsafe { libc::fdopendir(dup_fd) };
    if dirp.is_null() {
        let err = std::io::Error::last_os_error();
        unsafe {
            libc::close(dup_fd);
        }
        return Err(CloneError::new(err.to_string()).with_effect(effect));
    }
    struct DirGuard(*mut libc::DIR);
    impl Drop for DirGuard {
        fn drop(&mut self) {
            unsafe {
                libc::closedir(self.0);
            }
        }
    }
    let _guard = DirGuard(dirp);
    unsafe {
        libc::rewinddir(dirp);
    }
    loop {
        clear_errno();
        let entry = unsafe { libc::readdir(dirp) };
        if entry.is_null() {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error().unwrap_or(0) != 0 {
                return Err(CloneError::new(err.to_string()).with_effect(effect));
            }
            return Ok(());
        }
        let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
        if name.to_bytes() != b"." && name.to_bytes() != b".." {
            return Err(CloneError::new(
                "Choose an empty folder or a new folder name before cloning.",
            )
            .with_reason(ProjectCloneFailureReason::DestinationNotEmpty)
            .with_effect(effect));
        }
    }
}

pub(super) fn clear_errno() {
    #[cfg(target_os = "linux")]
    // SAFETY: `__errno_location` returns a valid thread-local errno pointer.
    unsafe {
        *libc::__errno_location() = 0;
    }
    #[cfg(target_os = "macos")]
    // SAFETY: `__error` returns a valid thread-local errno pointer.
    unsafe {
        *libc::__error() = 0;
    }
}

/// Walk `..` from `dest_fd` using `openat(O_NOFOLLOW | O_DIRECTORY)` and `fstat` `(dev, ino)`
/// to prove `dest_fd` is strictly nested inside `root_id`.
pub(super) fn verify_fd_strictly_within_root(
    dest_fd: &OwnedFd,
    dest_id: FolderId,
    root_id: FolderId,
) -> std::io::Result<bool> {
    use crate::files::anchored::identity_of;

    if dest_id == root_id {
        return Ok(false);
    }
    let mut cur = dest_fd.try_clone()?;
    let mut cur_id = dest_id;
    for _ in 0..4096 {
        let raw = unsafe {
            libc::openat(
                cur.as_raw_fd(),
                c"..".as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if raw < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let parent = unsafe { OwnedFd::from_raw_fd(raw) };
        let parent_id = identity_of(&parent)?;
        if parent_id == root_id {
            return Ok(true);
        }
        if parent_id == cur_id {
            return Ok(false);
        }
        cur = parent;
        cur_id = parent_id;
    }
    Ok(false)
}

/// Resolve the kernel realpath of an open directory descriptor.
pub(super) fn real_path_of_fd(fd: &OwnedFd) -> std::io::Result<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        let link = std::fs::read_link(format!("/proc/self/fd/{}", fd.as_raw_fd()))?;
        if link.to_str().is_some_and(|s| s.ends_with(" (deleted)")) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "pinned directory was unlinked",
            ));
        }
        Ok(link)
    }
    #[cfg(target_os = "macos")]
    {
        let mut buf = [0u8; libc::PATH_MAX as usize];
        // SAFETY: `F_GETPATH` writes a NUL-terminated path of at most `PATH_MAX` bytes into `buf`.
        if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETPATH, buf.as_mut_ptr()) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        let cstr = CStr::from_bytes_until_nul(&buf)
            .map_err(|_| std::io::Error::other("F_GETPATH returned unterminated path"))?;
        Ok(PathBuf::from(OsStr::from_bytes(cstr.to_bytes())))
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = fd;
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "kernel fd realpath is unsupported on this platform",
        ))
    }
}
