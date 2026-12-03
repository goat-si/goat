//! Fd-anchored cleanup for failed or aborted project clones.
//!
//! On Unix, every deletion runs strictly relative to pinned directory file descriptors
//! (`openat(O_NOFOLLOW | O_DIRECTORY)`, `fstatat(AT_SYMLINK_NOFOLLOW)`, `unlinkat`) after
//! re-verifying the pinned handle's `(dev, ino)` identity and kernel realpath against
//! `ClonePathPolicy`. No path string is re-resolved during cleanup, closing the delete-side
//! TOCTOU symlink race.

#[cfg(test)]
use std::path::Path;
use std::path::PathBuf;

use super::clone::{CloneError, FolderId};
use super::clone_policy::ClonePathPolicy;

#[cfg(unix)]
use std::ffi::{CString, OsStr, OsString};
#[cfg(unix)]
use std::os::fd::{AsRawFd, OwnedFd};
#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;

/// Pinned handle allowing safe, path-free cleanup of a cloned (or partially cloned) directory.
pub(crate) struct PinnedCleanupHandle {
    #[cfg(unix)]
    parent_fd: OwnedFd,
    #[cfg(unix)]
    leaf_name: OsString,
    #[cfg(unix)]
    dest_fd: OwnedFd,
    #[cfg(unix)]
    dest_id: FolderId,
    #[cfg(not(unix))]
    path: PathBuf,
    created_by_clone: bool,
    #[cfg(test)]
    real_path: PathBuf,
}

impl PinnedCleanupHandle {
    #[cfg(unix)]
    pub(crate) fn new_unix(
        parent_fd: OwnedFd,
        leaf_name: OsString,
        dest_fd: OwnedFd,
        dest_id: FolderId,
        created_by_clone: bool,
        #[cfg(test)] real_path: PathBuf,
    ) -> Self {
        Self {
            parent_fd,
            leaf_name,
            dest_fd,
            dest_id,
            created_by_clone,
            #[cfg(test)]
            real_path,
        }
    }

    #[cfg(not(unix))]
    pub(crate) fn new_fallback(
        path: PathBuf,
        created_by_clone: bool,
        #[cfg(test)] real_path: PathBuf,
    ) -> Self {
        Self {
            path,
            created_by_clone,
            #[cfg(test)]
            real_path,
        }
    }

    #[cfg(test)]
    pub(crate) fn real_path(&self) -> &Path {
        &self.real_path
    }

    /// Best-effort rollback of an empty leaf directory we just created (e.g., if a concurrent
    /// claim collision is detected right after opening). Never deletes files and never resolves
    /// a path string.
    pub(crate) fn remove_empty_created_leaf(&self) {
        if !self.created_by_clone {
            return;
        }
        #[cfg(unix)]
        rollback_empty_created_leaf_unix(&self.parent_fd, &self.leaf_name, Some(self.dest_id));
        #[cfg(not(unix))]
        let _ = std::fs::remove_dir(&self.path);
    }

    /// Discard a partial or aborted clone strictly through the pinned handles.
    pub(crate) fn discard(self, policy: &ClonePathPolicy) -> Result<(), CloneError> {
        #[cfg(unix)]
        {
            self.discard_unix(policy)
        }
        #[cfg(not(unix))]
        {
            super::clone::discard_pinned_partial_clone_with_policy(
                &self.path,
                self.created_by_clone,
                policy,
                None,
            )
        }
    }

    #[cfg(unix)]
    fn discard_unix(self, policy: &ClonePathPolicy) -> Result<(), CloneError> {
        use super::clone_policy::check_canonical_destination_against_policy;
        use crate::files::anchored::identity_of;
        use goat2_contracts::ProjectCloneFailureReason;
        use std::time::Duration;

        // 1. Confirm the pinned destination descriptor still refers to the exact folder we opened.
        let current_id = identity_of(&self.dest_fd).map_err(|e| CloneError::new(e.to_string()))?;
        if current_id != self.dest_id {
            return Err(CloneError::new(
                "Refusing to remove a replaced clone destination.",
            ));
        }

        // 2. Re-check the kernel realpath of the pinned fd against the policy and hard denylist
        //    (defends against a concurrent rename of the folder out of the allowed root).
        let current_real_path = real_path_of_fd(&self.dest_fd).map_err(|e| {
            CloneError::new(format!("Could not verify pinned destination path: {e}"))
        })?;
        check_canonical_destination_against_policy(&current_real_path, policy)?;

        // 3. Refuse to wipe unrelated non-git contents.
        let entries = read_dir_names_at(&self.dest_fd).map_err(|e| {
            CloneError::new(e.to_string())
                .with_reason(ProjectCloneFailureReason::DestinationNotDirectory)
        })?;
        if !entries.is_empty() && !entries.iter().any(|name| name == ".git") {
            return Err(CloneError::new("Refusing to remove unrelated files.")
                .with_reason(ProjectCloneFailureReason::DestinationNotEmpty));
        }

        // 4. Empty the pinned destination fd using fd-relative syscalls only (never following
        //    symlinks), then remove the leaf via `unlinkat(parent_fd, leaf, AT_REMOVEDIR)` only if
        //    it still has the exact `(dev, ino)` we created.
        for attempt in 0..5 {
            match remove_dir_contents_at(&self.dest_fd, 0) {
                Ok(()) => {
                    if self.created_by_clone {
                        match stat_at_nofollow(&self.parent_fd, &self.leaf_name) {
                            Ok((found_id, true)) if found_id == self.dest_id => {
                                match unlink_at(
                                    &self.parent_fd,
                                    &self.leaf_name,
                                    libc::AT_REMOVEDIR,
                                ) {
                                    Ok(()) => {}
                                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                                    Err(e) if attempt < 4 => {
                                        let _ = e;
                                        std::thread::sleep(Duration::from_millis(100));
                                        continue;
                                    }
                                    Err(e) => return Err(CloneError::new(e.to_string())),
                                }
                            }
                            Ok(_) => {
                                return Err(CloneError::new(
                                    "Refusing to remove a replaced clone destination.",
                                ));
                            }
                            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                            Err(e) if attempt < 4 => {
                                let _ = e;
                                std::thread::sleep(Duration::from_millis(100));
                                continue;
                            }
                            Err(e) => return Err(CloneError::new(e.to_string())),
                        }
                    }
                    #[cfg(test)]
                    super::clone_race_tests::pause_at(&self.real_path, "cleanup");
                    return Ok(());
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(e) if attempt == 4 => return Err(CloneError::new(e.to_string())),
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
        }
        unreachable!()
    }
}

/// Remove a freshly created empty leaf directory strictly relative to `parent_fd` using
/// `unlinkat(AT_REMOVEDIR)`. Never follows symlinks, never removes non-empty directories, and
/// verifies `(dev, ino)` first when `expected_id` is supplied.
#[cfg(unix)]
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

#[cfg(unix)]
const MAX_CLEANUP_DEPTH: usize = 128;

#[cfg(unix)]
fn remove_dir_contents_at(dir_fd: &OwnedFd, depth: usize) -> std::io::Result<()> {
    use crate::files::anchored::open_dir_at;

    if depth > MAX_CLEANUP_DEPTH {
        return Err(std::io::Error::other(
            "Clone cleanup exceeded maximum directory nesting depth.",
        ));
    }

    let names = read_dir_names_at(dir_fd)?;
    for name in names {
        let is_dir = match stat_at_nofollow(dir_fd, &name) {
            Ok((_, is_dir)) => is_dir,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        if is_dir {
            match open_dir_at(dir_fd, &name) {
                Ok(child_fd) => {
                    remove_dir_contents_at(&child_fd, depth + 1)?;
                    drop(child_fd);
                    unlink_at_with_chmod(dir_fd, &name, libc::AT_REMOVEDIR)?;
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e)
                    if e.raw_os_error() == Some(libc::ELOOP)
                        || e.raw_os_error() == Some(libc::ENOTDIR) =>
                {
                    // Replaced concurrently with a symlink or non-directory: unlink the entry
                    // itself without following it.
                    unlink_at_with_chmod(dir_fd, &name, 0)?;
                }
                Err(e) => return Err(e),
            }
        } else {
            unlink_at_with_chmod(dir_fd, &name, 0)?;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn unlink_at_with_chmod(dir_fd: &OwnedFd, name: &OsStr, flags: libc::c_int) -> std::io::Result<()> {
    match unlink_at(dir_fd, name, flags) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e)
            if e.raw_os_error() == Some(libc::EACCES) || e.raw_os_error() == Some(libc::EPERM) =>
        {
            // `fchmod` operates strictly on the already-pinned directory fd (no path resolution).
            let _ = unsafe { libc::fchmod(dir_fd.as_raw_fd(), 0o700) };
            match unlink_at(dir_fd, name, flags) {
                Ok(()) => Ok(()),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(err) => Err(err),
            }
        }
        Err(e) => Err(e),
    }
}

#[cfg(unix)]
fn unlink_at(dir_fd: &OwnedFd, name: &OsStr, flags: libc::c_int) -> std::io::Result<()> {
    let c_name = CString::new(name.as_bytes()).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "entry name contains NUL byte",
        )
    })?;
    let rc = unsafe { libc::unlinkat(dir_fd.as_raw_fd(), c_name.as_ptr(), flags) };
    if rc < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(unix)]
fn stat_at_nofollow(dir_fd: &OwnedFd, name: &OsStr) -> std::io::Result<(FolderId, bool)> {
    let c_name = CString::new(name.as_bytes()).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "entry name contains NUL byte",
        )
    })?;
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    let rc = unsafe {
        libc::fstatat(
            dir_fd.as_raw_fd(),
            c_name.as_ptr(),
            &mut stat,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if rc < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let id = (stat.st_dev as u64, stat.st_ino as u64);
    let is_dir = (stat.st_mode & libc::S_IFMT) == libc::S_IFDIR;
    Ok((id, is_dir))
}

#[cfg(unix)]
fn read_dir_names_at(dir_fd: &OwnedFd) -> std::io::Result<Vec<OsString>> {
    use std::ffi::CStr;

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
    // Reset directory stream to start in case the descriptor was previously iterated.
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

#[cfg(unix)]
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
#[cfg(unix)]
pub(super) fn verify_fd_strictly_within_root(
    dest_fd: &OwnedFd,
    dest_id: FolderId,
    root_id: FolderId,
) -> std::io::Result<bool> {
    use crate::files::anchored::identity_of;
    use std::os::fd::FromRawFd;

    if dest_id == root_id {
        return Ok(false);
    }
    let mut cur = dest_fd.try_clone()?;
    let mut cur_id = dest_id;
    for _ in 0..4096 {
        // SAFETY: valid open directory fd and NUL-terminated `".."`.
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
        // SAFETY: `raw` was just opened by `openat`.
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
#[cfg(unix)]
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
        use std::ffi::CStr;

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
