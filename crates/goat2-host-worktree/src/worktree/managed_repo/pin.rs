//! Pinned-root TOCTOU guards, cross-platform nonblocking advisory locks, and descriptor-relative
//! staging directory cleanup for managed bare repositories (`<data_dir>/repos/...`).

#[cfg(not(unix))]
use std::path::Path;
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[cfg(unix)]
use super::MANAGED_REPOS_DIR;
use super::ManagedRepoError;
#[cfg(not(unix))]
use super::{is_managed_bare_repo_root, managed_repos_root};

/// Maximum time a launch waits for another process's repository file lock before failing.
pub(super) const LOCK_WAIT_TIMEOUT: Duration = Duration::from_secs(120);

pub(super) struct PinnedParent {
    #[cfg(unix)]
    pub(super) repos_root_id: (u64, u64),
    #[cfg(unix)]
    pub(super) parent_fd: std::os::fd::OwnedFd,
    #[cfg(unix)]
    pub(super) parent_id: (u64, u64),
    pub(super) parent_path: PathBuf,
    pub(super) leaf_name: String,
}

/// Removes a private staging directory on drop unless disarmed after atomic publish.
///
/// On Unix, cleanup operates strictly relative to the pinned `parent_fd` after verifying the
/// staging directory's `(dev, ino)` identity, never via mutable absolute pathnames (P0-4).
pub(super) struct StagingDirGuard {
    #[cfg(unix)]
    parent_fd: std::os::fd::OwnedFd,
    #[cfg(unix)]
    staging_name: String,
    #[cfg(unix)]
    staging_id: (u64, u64),
    #[cfg(not(unix))]
    path: PathBuf,
    armed: std::sync::atomic::AtomicBool,
}

impl StagingDirGuard {
    #[cfg(unix)]
    pub(super) fn new_unix(
        parent_fd: std::os::fd::OwnedFd,
        staging_name: String,
        staging_id: (u64, u64),
    ) -> Self {
        Self {
            parent_fd,
            staging_name,
            staging_id,
            armed: std::sync::atomic::AtomicBool::new(true),
        }
    }

    #[cfg(not(unix))]
    pub(super) fn new_non_unix(path: PathBuf) -> Self {
        Self {
            path,
            armed: std::sync::atomic::AtomicBool::new(true),
        }
    }

    pub(super) fn disarm(&self) {
        self.armed
            .store(false, std::sync::atomic::Ordering::Release);
    }
}

impl Drop for StagingDirGuard {
    fn drop(&mut self) {
        if !self.armed.load(std::sync::atomic::Ordering::Acquire) {
            return;
        }
        #[cfg(unix)]
        {
            let _ =
                unix_pin::remove_dir_tree_at(&self.parent_fd, &self.staging_name, self.staging_id);
        }
        #[cfg(not(unix))]
        {
            if std::fs::symlink_metadata(&self.path).is_ok_and(|m| !m.file_type().is_symlink()) {
                let _ = std::fs::remove_dir_all(&self.path);
            }
        }
    }
}

fn open_lock_file(pinned: &PinnedParent, lock_name: &str) -> std::io::Result<std::fs::File> {
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::fd::{AsRawFd, FromRawFd};

        let c = CString::new(lock_name).map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "NUL in lock name")
        })?;
        let flags = libc::O_CREAT | libc::O_RDWR | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        // SAFETY: valid open dirfd and NUL-terminated single segment name with O_NOFOLLOW.
        let raw = unsafe {
            libc::openat(
                pinned.parent_fd.as_raw_fd(),
                c.as_ptr(),
                flags,
                0o600 as libc::c_uint,
            )
        };
        if raw < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: `raw >= 0` is a freshly opened owned descriptor.
        Ok(unsafe { std::fs::File::from_raw_fd(raw) })
    }
    #[cfg(not(unix))]
    {
        let lock_path = pinned.parent_path.join(lock_name);
        if std::fs::symlink_metadata(&lock_path).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "Refused symlink lock file",
            ));
        }
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
    }
}

/// Acquires an exclusive cross-process OS advisory lock on both Unix (`flock(LOCK_EX | LOCK_NB)`)
/// and Windows (`LockFileEx` nonblocking via `File::try_lock`), bounded by `timeout` and
/// immediately interruptible via `cancel` with zero leaked blocking worker threads (P1-2, P1-7).
pub(super) async fn acquire_file_lock_cancellable(
    pinned: &PinnedParent,
    lock_name: &str,
    url_key: &str,
    timeout: Duration,
    cancel: Option<tokio::sync::watch::Receiver<bool>>,
) -> Result<std::fs::File, ManagedRepoError> {
    let file = open_lock_file(pinned, lock_name).map_err(|e| {
        ManagedRepoError::UnsafePath(format!("Could not open managed repository lock: {e}"))
    })?;
    let deadline = Instant::now() + timeout;
    let mut backoff = Duration::from_millis(20);
    let _ = url_key;
    loop {
        if cancel.as_ref().is_some_and(|rx| *rx.borrow()) {
            return Err(ManagedRepoError::Stopped(
                "Managed repository bootstrap stopped.".into(),
            ));
        }
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(std::fs::TryLockError::WouldBlock) => {
                #[cfg(any(test, feature = "test-support"))]
                super::test_hooks::notify_lock_wait_entered(url_key);
                let now = Instant::now();
                if now >= deadline {
                    return Err(ManagedRepoError::Fetch(
                        "Timed out waiting for managed repository lock.".into(),
                    ));
                }
                let wait = backoff.min(deadline.saturating_duration_since(now));
                backoff = (backoff * 2).min(Duration::from_millis(200));
                tokio::select! {
                    biased;
                    () = super::stop_signal(cancel.clone()) => {
                        return Err(ManagedRepoError::Stopped(
                            "Managed repository bootstrap stopped.".into(),
                        ));
                    }
                    () = tokio::time::sleep(wait) => {}
                }
            }
            Err(std::fs::TryLockError::Error(e)) => {
                return Err(ManagedRepoError::UnsafePath(format!(
                    "Could not acquire managed repository lock: {e}"
                )));
            }
        }
    }
}

#[cfg(unix)]
pub(super) mod unix_pin {
    use std::ffi::{CStr, CString, OsStr};
    use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;
    use std::path::Path;

    use super::{MANAGED_REPOS_DIR, ManagedRepoError, PinnedParent};

    fn cstr(s: &OsStr) -> Result<CString, ManagedRepoError> {
        CString::new(s.as_bytes())
            .map_err(|_| ManagedRepoError::UnsafePath("Path contains interior NUL byte.".into()))
    }

    pub(in crate::worktree::managed_repo) fn fstat_id(
        fd: &OwnedFd,
    ) -> Result<(u64, u64), ManagedRepoError> {
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: `fd` is an open file descriptor and `st` is valid out-memory.
        if unsafe { libc::fstat(fd.as_raw_fd(), &mut st) } != 0 {
            return Err(ManagedRepoError::UnsafePath(format!(
                "Could not stat pinned directory: {}",
                std::io::Error::last_os_error()
            )));
        }
        Ok((st.st_dev as u64, st.st_ino as u64))
    }

    pub(in crate::worktree::managed_repo) fn open_dir_nofollow(
        path: &Path,
    ) -> Result<OwnedFd, ManagedRepoError> {
        let c = cstr(path.as_os_str())?;
        let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        // SAFETY: valid NUL-terminated path with O_NOFOLLOW | O_DIRECTORY | O_CLOEXEC.
        let raw = unsafe { libc::open(c.as_ptr(), flags) };
        if raw < 0 {
            return Err(ManagedRepoError::UnsafePath(format!(
                "Refused unsafe or unreadable managed repo root {}: {}",
                path.display(),
                std::io::Error::last_os_error()
            )));
        }
        // SAFETY: `raw >= 0` is a freshly opened owned descriptor.
        Ok(unsafe { OwnedFd::from_raw_fd(raw) })
    }

    pub(in crate::worktree::managed_repo) fn open_dir_at(
        parent: &OwnedFd,
        name: &str,
    ) -> std::io::Result<OwnedFd> {
        let c = CString::new(name)
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "NUL in name"))?;
        let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        // SAFETY: valid open dirfd and NUL-terminated single segment name.
        let raw = unsafe { libc::openat(parent.as_raw_fd(), c.as_ptr(), flags) };
        if raw < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: `raw >= 0` is a freshly opened owned descriptor.
        Ok(unsafe { OwnedFd::from_raw_fd(raw) })
    }

    pub(in crate::worktree::managed_repo) fn mkdir_at_0700(
        parent: &OwnedFd,
        name: &str,
    ) -> std::io::Result<()> {
        let c = CString::new(name)
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "NUL in name"))?;
        // SAFETY: valid open dirfd and NUL-terminated single segment name.
        if unsafe { libc::mkdirat(parent.as_raw_fd(), c.as_ptr(), 0o700 as libc::mode_t) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }

    /// Enforces `0700` permissions on `fd`, propagating `fchmod` errors and re-verifying the
    /// resulting mode bits via `fstat` (P2-2).
    pub(in crate::worktree::managed_repo) fn enforce_dir_mode_0700(
        fd: &OwnedFd,
    ) -> Result<(), ManagedRepoError> {
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: `fd` is an open directory descriptor.
        if unsafe { libc::fstat(fd.as_raw_fd(), &mut st) } != 0 {
            return Err(ManagedRepoError::UnsafePath(format!(
                "Could not stat managed repo directory: {}",
                std::io::Error::last_os_error()
            )));
        }
        // SAFETY: `geteuid` has no preconditions.
        let euid = unsafe { libc::geteuid() };
        if st.st_uid != euid {
            return Err(ManagedRepoError::UnsafePath(
                "Managed repository directory is owned by another user.".into(),
            ));
        }
        if (st.st_mode & 0o777) != 0o700 {
            // SAFETY: `fd` is an open directory owned by this process's euid.
            if unsafe { libc::fchmod(fd.as_raw_fd(), 0o700 as libc::mode_t) } != 0 {
                return Err(ManagedRepoError::UnsafePath(format!(
                    "Could not enforce 0700 permissions on managed repo directory: {}",
                    std::io::Error::last_os_error()
                )));
            }
            // SAFETY: re-stat `fd` to verify the filesystem actually applied exact 0700.
            if unsafe { libc::fstat(fd.as_raw_fd(), &mut st) } != 0 {
                return Err(ManagedRepoError::UnsafePath(format!(
                    "Could not re-stat managed repo directory after chmod: {}",
                    std::io::Error::last_os_error()
                )));
            }
            if (st.st_mode & 0o777) != 0o700 {
                return Err(ManagedRepoError::UnsafePath(format!(
                    "Managed repository directory permissions remained {:04o} instead of 0700.",
                    st.st_mode & 0o777
                )));
            }
        }
        Ok(())
    }

    pub(in crate::worktree::managed_repo) fn verify_within_root(
        child: &OwnedFd,
        root_id: (u64, u64),
    ) -> Result<bool, ManagedRepoError> {
        let mut cur = child
            .try_clone()
            .map_err(|e| ManagedRepoError::UnsafePath(e.to_string()))?;
        let mut cur_id = fstat_id(&cur)?;
        for _ in 0..32 {
            if cur_id == root_id {
                return Ok(true);
            }
            let parent = open_dir_at(&cur, "..").map_err(|e| {
                ManagedRepoError::UnsafePath(format!("Containment walk failed: {e}"))
            })?;
            let parent_id = fstat_id(&parent)?;
            if parent_id == cur_id {
                return Ok(false);
            }
            cur = parent;
            cur_id = parent_id;
        }
        Ok(false)
    }

    /// Verifies that `pinned.parent_path/<name>` still resolves to the exact pinned `(dev, ino)`
    /// child inside `pinned.parent_fd` and remains inside `pinned.repos_root_id` (P0-4).
    pub(in crate::worktree::managed_repo) fn verify_child_identity(
        pinned: &PinnedParent,
        name: &str,
        expected_id: (u64, u64),
        expected_path: &Path,
    ) -> Result<(), ManagedRepoError> {
        if !verify_within_root(&pinned.parent_fd, pinned.repos_root_id)? {
            return Err(ManagedRepoError::UnsafePath(
                "Managed repository parent directory escaped pinned repos root.".into(),
            ));
        }
        let parent_meta = std::fs::symlink_metadata(&pinned.parent_path).map_err(|e| {
            ManagedRepoError::UnsafePath(format!(
                "Could not verify managed repository parent path: {e}"
            ))
        })?;
        if parent_meta.file_type().is_symlink()
            || (parent_meta.dev(), parent_meta.ino()) != pinned.parent_id
        {
            return Err(ManagedRepoError::UnsafePath(
                "Managed repository parent path changed identity during operation.".into(),
            ));
        }
        let child_fd = open_dir_at(&pinned.parent_fd, name).map_err(|e| {
            ManagedRepoError::UnsafePath(format!(
                "Could not reopen pinned managed repository directory {name}: {e}"
            ))
        })?;
        if fstat_id(&child_fd)? != expected_id {
            return Err(ManagedRepoError::UnsafePath(
                "Managed repository directory changed identity during operation.".into(),
            ));
        }
        if !verify_within_root(&child_fd, pinned.repos_root_id)? {
            return Err(ManagedRepoError::UnsafePath(
                "Managed repository directory escaped pinned repos root.".into(),
            ));
        }
        let path_meta = std::fs::symlink_metadata(expected_path).map_err(|e| {
            ManagedRepoError::UnsafePath(format!(
                "Could not verify managed repository path identity: {e}"
            ))
        })?;
        if path_meta.file_type().is_symlink() || (path_meta.dev(), path_meta.ino()) != expected_id {
            return Err(ManagedRepoError::UnsafePath(
                "Managed repository path no longer matches pinned directory identity.".into(),
            ));
        }
        Ok(())
    }

    pub(in crate::worktree::managed_repo) fn stat_leaf_nofollow(
        parent: &OwnedFd,
        name: &str,
    ) -> Result<Option<libc::stat>, ManagedRepoError> {
        let c = CString::new(name)
            .map_err(|_| ManagedRepoError::UnsafePath("NUL in leaf name.".into()))?;
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: valid open dirfd, NUL-terminated name, AT_SYMLINK_NOFOLLOW.
        let rc = unsafe {
            libc::fstatat(
                parent.as_raw_fd(),
                c.as_ptr(),
                &mut st,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if rc != 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::NotFound {
                return Ok(None);
            }
            return Err(ManagedRepoError::UnsafePath(format!(
                "Could not inspect managed repository leaf: {err}"
            )));
        }
        Ok(Some(st))
    }

    pub(in crate::worktree::managed_repo) fn is_symlink_stat(st: &libc::stat) -> bool {
        (st.st_mode & libc::S_IFMT) == libc::S_IFLNK
    }

    pub(in crate::worktree::managed_repo) fn is_dir_stat(st: &libc::stat) -> bool {
        (st.st_mode & libc::S_IFMT) == libc::S_IFDIR
    }

    pub(in crate::worktree::managed_repo) fn fsync_fd(fd: &OwnedFd) {
        // SAFETY: `fd` is a valid open directory descriptor on Unix.
        let _ = unsafe { libc::fsync(fd.as_raw_fd()) };
    }

    pub(in crate::worktree::managed_repo) fn unlink_dir_at(
        parent: &OwnedFd,
        name: &str,
    ) -> std::io::Result<()> {
        let c = CString::new(name)
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "NUL in name"))?;
        // SAFETY: valid open dirfd and NUL-terminated single segment name.
        if unsafe { libc::unlinkat(parent.as_raw_fd(), c.as_ptr(), libc::AT_REMOVEDIR) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }

    /// Recursively removes `name` beneath `parent` strictly via descriptor-relative `openat` +
    /// `unlinkat`, refusing to delete if the root entry's `(dev, ino)` does not match `expected_id`
    /// and never following symlinks (P0-4).
    pub(in crate::worktree::managed_repo) fn remove_dir_tree_at(
        parent: &OwnedFd,
        name: &str,
        expected_id: (u64, u64),
    ) -> std::io::Result<()> {
        let dir_fd = open_dir_at(parent, name)?;
        let actual = fstat_id(&dir_fd).map_err(|e| std::io::Error::other(e.to_string()))?;
        if actual != expected_id {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "Staging directory identity changed before cleanup",
            ));
        }
        clear_dir_contents(dir_fd)?;
        unlink_dir_at(parent, name)
    }

    fn clear_dir_contents(dir_fd: OwnedFd) -> std::io::Result<()> {
        let raw_fd = dir_fd.into_raw_fd();
        // SAFETY: `raw_fd` is a valid owned directory fd transferred to `fdopendir`.
        let dir = unsafe { libc::fdopendir(raw_fd) };
        if dir.is_null() {
            let err = std::io::Error::last_os_error();
            // SAFETY: `fdopendir` failed so we still own `raw_fd`.
            unsafe { libc::close(raw_fd) };
            return Err(err);
        }
        struct DirGuard(*mut libc::DIR);
        impl Drop for DirGuard {
            fn drop(&mut self) {
                // SAFETY: `self.0` was returned by `fdopendir` and is closed once here.
                unsafe { libc::closedir(self.0) };
            }
        }
        let guard = DirGuard(dir);
        // SAFETY: `guard.0` is an open `DIR*`.
        let dfd = unsafe { libc::dirfd(guard.0) };
        loop {
            // SAFETY: `guard.0` is a valid `DIR*`.
            let entry = unsafe { libc::readdir(guard.0) };
            if entry.is_null() {
                break;
            }
            // SAFETY: `d_name` is a NUL-terminated C string inside the dirent struct.
            let name_c = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
            let bytes = name_c.to_bytes();
            if bytes == b"." || bytes == b".." {
                continue;
            }
            let mut st: libc::stat = unsafe { std::mem::zeroed() };
            // SAFETY: valid dirfd and NUL-terminated child entry name.
            if unsafe { libc::fstatat(dfd, name_c.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) }
                != 0
            {
                continue;
            }
            if is_dir_stat(&st) {
                let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
                // SAFETY: valid dirfd and NUL-terminated entry name.
                let sub_raw = unsafe { libc::openat(dfd, name_c.as_ptr(), flags) };
                if sub_raw >= 0 {
                    // SAFETY: `sub_raw >= 0` is a freshly opened directory fd.
                    let sub_fd = unsafe { OwnedFd::from_raw_fd(sub_raw) };
                    let _ = clear_dir_contents(sub_fd);
                }
                // SAFETY: valid dirfd and NUL-terminated directory name.
                unsafe { libc::unlinkat(dfd, name_c.as_ptr(), libc::AT_REMOVEDIR) };
            } else {
                // SAFETY: valid dirfd and NUL-terminated non-directory entry name.
                unsafe { libc::unlinkat(dfd, name_c.as_ptr(), 0) };
            }
        }
        Ok(())
    }

    pub(in crate::worktree::managed_repo) fn rename_at(
        parent: &OwnedFd,
        from: &str,
        to: &str,
    ) -> std::io::Result<()> {
        let from_c = CString::new(from)
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "NUL in name"))?;
        let to_c = CString::new(to)
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "NUL in name"))?;
        // SAFETY: `parent` is a pinned dirfd and both names are single NUL-terminated segments.
        if unsafe {
            libc::renameat(
                parent.as_raw_fd(),
                from_c.as_ptr(),
                parent.as_raw_fd(),
                to_c.as_ptr(),
            )
        } != 0
        {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }

    pub(in crate::worktree::managed_repo) fn pin_parent_dir(
        data_dir: &Path,
        segments: &[String],
    ) -> Result<PinnedParent, ManagedRepoError> {
        use std::os::unix::fs::DirBuilderExt;

        let Some((leaf_name, parents)) = segments.split_last() else {
            return Err(ManagedRepoError::InvalidInput(
                "Missing repository path segments.".into(),
            ));
        };
        std::fs::create_dir_all(data_dir).map_err(|e| {
            ManagedRepoError::UnsafePath(format!(
                "Could not create host data directory {}: {e}",
                data_dir.display()
            ))
        })?;
        let repos_root = data_dir.join(MANAGED_REPOS_DIR);
        match std::fs::symlink_metadata(&repos_root) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(ManagedRepoError::UnsafePath(
                    "Managed repos root is a symlink (refused).".into(),
                ));
            }
            Ok(meta) if !meta.is_dir() => {
                return Err(ManagedRepoError::UnsafePath(
                    "Managed repos root is not a directory.".into(),
                ));
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let mut builder = std::fs::DirBuilder::new();
                builder.mode(0o700);
                if let Err(err) = builder.create(&repos_root)
                    && err.kind() != std::io::ErrorKind::AlreadyExists
                {
                    return Err(ManagedRepoError::UnsafePath(format!(
                        "Could not create managed repos root: {err}"
                    )));
                }
            }
            Err(e) => {
                return Err(ManagedRepoError::UnsafePath(format!(
                    "Could not inspect managed repos root: {e}"
                )));
            }
        }
        let root_fd = open_dir_nofollow(&repos_root)?;
        enforce_dir_mode_0700(&root_fd)?;
        let root_id = fstat_id(&root_fd)?;
        let mut cur_fd = root_fd
            .try_clone()
            .map_err(|e| ManagedRepoError::UnsafePath(e.to_string()))?;
        let mut cur_path = std::fs::canonicalize(&repos_root).unwrap_or(repos_root);
        for seg in parents {
            let next_fd = match open_dir_at(&cur_fd, seg) {
                Ok(fd) => fd,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    match mkdir_at_0700(&cur_fd, seg) {
                        Ok(()) => {}
                        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                        Err(e) => {
                            return Err(ManagedRepoError::UnsafePath(format!(
                                "Could not create managed repo directory segment {seg}: {e}"
                            )));
                        }
                    }
                    open_dir_at(&cur_fd, seg).map_err(|e| {
                        ManagedRepoError::UnsafePath(format!(
                            "Refused unsafe managed repo directory segment {seg}: {e}"
                        ))
                    })?
                }
                Err(err) => {
                    return Err(ManagedRepoError::UnsafePath(format!(
                        "Refused unsafe managed repo directory segment {seg}: {err}"
                    )));
                }
            };
            enforce_dir_mode_0700(&next_fd)?;
            cur_fd = next_fd;
            cur_path.push(seg);
        }
        if !verify_within_root(&cur_fd, root_id)? {
            return Err(ManagedRepoError::UnsafePath(
                "Managed repository parent directory escaped pinned repos root.".into(),
            ));
        }
        let parent_id = fstat_id(&cur_fd)?;
        Ok(PinnedParent {
            repos_root_id: root_id,
            parent_fd: cur_fd,
            parent_id,
            parent_path: cur_path,
            leaf_name: leaf_name.clone(),
        })
    }
}

#[cfg(not(unix))]
pub(super) fn pin_parent_dir(
    data_dir: &Path,
    segments: &[String],
) -> Result<PinnedParent, ManagedRepoError> {
    let Some((leaf_name, parents)) = segments.split_last() else {
        return Err(ManagedRepoError::InvalidInput(
            "Missing repository path segments.".into(),
        ));
    };
    std::fs::create_dir_all(data_dir).map_err(|e| {
        ManagedRepoError::UnsafePath(format!(
            "Could not create host data directory {}: {e}",
            data_dir.display()
        ))
    })?;
    let repos_root = managed_repos_root(data_dir);
    // Reject symlinks/junctions on `<data_dir>/repos` BEFORE canonicalizing (P1-2).
    match std::fs::symlink_metadata(&repos_root) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(ManagedRepoError::UnsafePath(
                "Managed repos root is a symlink or junction (refused).".into(),
            ));
        }
        Ok(meta) if !meta.is_dir() => {
            return Err(ManagedRepoError::UnsafePath(
                "Managed repos root is not a directory.".into(),
            ));
        }
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if let Err(err) = std::fs::create_dir(&repos_root)
                && err.kind() != std::io::ErrorKind::AlreadyExists
            {
                return Err(ManagedRepoError::UnsafePath(format!(
                    "Could not create managed repos root: {err}"
                )));
            }
            if std::fs::symlink_metadata(&repos_root).is_ok_and(|m| m.file_type().is_symlink()) {
                return Err(ManagedRepoError::UnsafePath(
                    "Managed repos root is a symlink or junction (refused).".into(),
                ));
            }
        }
        Err(e) => {
            return Err(ManagedRepoError::UnsafePath(format!(
                "Could not inspect managed repos root: {e}"
            )));
        }
    }
    let mut cur_path = std::fs::canonicalize(&repos_root).map_err(|e| {
        ManagedRepoError::UnsafePath(format!("Could not resolve managed repos root: {e}"))
    })?;
    for seg in parents {
        cur_path.push(seg);
        match std::fs::symlink_metadata(&cur_path) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(ManagedRepoError::UnsafePath(format!(
                    "Refused symlink or junction in managed repo path: {}",
                    cur_path.display()
                )));
            }
            Ok(meta) if !meta.is_dir() => {
                return Err(ManagedRepoError::UnsafePath(format!(
                    "Managed repo parent is not a directory: {}",
                    cur_path.display()
                )));
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if let Err(err) = std::fs::create_dir(&cur_path)
                    && err.kind() != std::io::ErrorKind::AlreadyExists
                {
                    return Err(ManagedRepoError::UnsafePath(format!(
                        "Could not create managed repo parent: {err}"
                    )));
                }
                if std::fs::symlink_metadata(&cur_path).is_ok_and(|m| m.file_type().is_symlink()) {
                    return Err(ManagedRepoError::UnsafePath(format!(
                        "Refused symlink or junction in managed repo path: {}",
                        cur_path.display()
                    )));
                }
            }
            Err(e) => {
                return Err(ManagedRepoError::UnsafePath(format!(
                    "Could not inspect managed repo parent: {e}"
                )));
            }
        }
    }
    if !is_managed_bare_repo_root(data_dir, &cur_path.join(leaf_name)) {
        return Err(ManagedRepoError::UnsafePath(
            "Managed repository destination escaped pinned repos root.".into(),
        ));
    }
    Ok(PinnedParent {
        parent_path: cur_path,
        leaf_name: leaf_name.clone(),
    })
}
