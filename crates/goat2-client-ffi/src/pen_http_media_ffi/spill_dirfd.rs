//! Descriptor-pinned directory operations (`DirFd`) with `O_NOFOLLOW` / `O_NONBLOCK` / `*at`
//! kernel confinement.
//!
//! On Unix (Linux, Android, macOS, iOS), every root walk, subdirectory walk, staging creation,
//! ownership/mode check, read-only seal, non-blocking identity probe, atomic `renameat`, and
//! cleanup executes relative to pinned kernel `OwnedFd` descriptors. Non-Unix targets explicitly
//! fail closed rather than silently degrading confinement guarantees.

/// Kernel file identity used to bind verified content to the directory entry being published or
/// cleaned up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct FileIdentity {
    pub(super) dev: u64,
    pub(super) ino: u64,
}

#[cfg(unix)]
mod unix_impl {
    use super::super::spill_dirfd_sys::{
        ModeT, fchmod, flags, flock, geteuid, linkat, mkdirat, openat, renameat, unlinkat,
    };
    use super::super::spill_types::MediaSpillError;
    use super::FileIdentity;
    use std::ffi::{CString, c_int, c_uint};
    use std::fs::File;
    use std::io::{self, ErrorKind};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;
    use std::path::Path;

    fn current_euid() -> u32 {
        // SAFETY: `geteuid()` takes no arguments and always succeeds.
        unsafe { geteuid() }
    }

    fn to_cstring(s: &std::ffi::OsStr) -> Result<CString, MediaSpillError> {
        CString::new(s.as_bytes()).map_err(|_| MediaSpillError::InvalidPath {
            reason: "path contains interior NUL byte".into(),
        })
    }

    fn map_open_err(err: io::Error, what: &str) -> MediaSpillError {
        if err.raw_os_error() == Some(flags::ELOOP) {
            return MediaSpillError::PathEscape {
                reason: format!("{what}: symlink rejected"),
            };
        }
        if err.kind() == ErrorKind::NotFound {
            return MediaSpillError::NotFound {
                reason: format!("{what}: not found"),
            };
        }
        if err.raw_os_error() == Some(flags::ENOTDIR) {
            return MediaSpillError::InvalidPath {
                reason: format!("{what}: not a directory"),
            };
        }
        MediaSpillError::Io {
            reason: format!("{what}: {}", err.kind()),
        }
    }

    fn open_dir_nofollow(
        dirfd: c_int,
        cpath: &CString,
        what: &str,
    ) -> Result<OwnedFd, MediaSpillError> {
        // Use traversal-capable flags (`O_PATH` on Linux/Android, `O_RDONLY` with `O_SEARCH`
        // fallback on Apple) so execute-only (`0o111`) ancestors such as Android `/data/user/0`
        // or iOS `/var/mobile/Containers` can still be walked safely with `O_NOFOLLOW`.
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let raw = {
            let open_flags =
                flags::O_PATH | flags::O_DIRECTORY | flags::O_NOFOLLOW | flags::O_CLOEXEC;
            // SAFETY: `dirfd` is AT_FDCWD or a valid open directory fd; `cpath` is NUL-terminated.
            unsafe { openat(dirfd, cpath.as_ptr(), open_flags) }
        };
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        let raw = {
            let open_flags = flags::O_RDONLY
                | flags::O_DIRECTORY
                | flags::O_NOFOLLOW
                | flags::O_NONBLOCK
                | flags::O_CLOEXEC;
            // SAFETY: `dirfd` is AT_FDCWD or a valid open directory fd; `cpath` is NUL-terminated.
            let first = unsafe { openat(dirfd, cpath.as_ptr(), open_flags) };
            if first < 0 && io::Error::last_os_error().kind() == ErrorKind::PermissionDenied {
                let search_flags = flags::O_SEARCH | flags::O_NOFOLLOW | flags::O_CLOEXEC;
                // SAFETY: `dirfd` is AT_FDCWD or a valid open directory fd; `cpath` is NUL-terminated.
                unsafe { openat(dirfd, cpath.as_ptr(), search_flags) }
            } else {
                first
            }
        };
        if raw >= 0 {
            // SAFETY: `raw` is a freshly returned valid file descriptor owned exclusively by us.
            return Ok(unsafe { OwnedFd::from_raw_fd(raw) });
        }
        let err = io::Error::last_os_error();
        // On Linux, `openat(..., O_DIRECTORY | O_NOFOLLOW)` on a symlink returns `ENOTDIR` rather
        // than `ELOOP`. Re-probe with `O_PATH | O_NOFOLLOW` (on Linux/Android) or
        // `O_RDONLY | O_NOFOLLOW | O_NONBLOCK` (never blocking on FIFOs) to distinguish a symlink
        // (`PathEscape`) from a regular/special file (`InvalidPath`).
        if err.raw_os_error() == Some(flags::ENOTDIR) {
            let probe_flags =
                flags::O_RDONLY | flags::O_NOFOLLOW | flags::O_NONBLOCK | flags::O_CLOEXEC;
            // SAFETY: `dirfd` is AT_FDCWD or a valid open directory fd; `cpath` is NUL-terminated.
            let probe = unsafe { openat(dirfd, cpath.as_ptr(), probe_flags) };
            if probe < 0 {
                if io::Error::last_os_error().raw_os_error() == Some(flags::ELOOP) {
                    return Err(MediaSpillError::PathEscape {
                        reason: format!("{what}: symlink rejected"),
                    });
                }
            } else {
                // SAFETY: `probe` is a newly opened valid fd; drop immediately to close.
                drop(unsafe { OwnedFd::from_raw_fd(probe) });
            }
        }
        Err(map_open_err(err, what))
    }

    /// Pinned kernel directory descriptor opened with `O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC`.
    #[derive(Debug)]
    pub struct DirFd {
        fd: OwnedFd,
    }

    impl DirFd {
        /// Opens the trusted filesystem root `/` as the anchor for no-follow component walks.
        pub fn open_fs_root() -> Result<Self, MediaSpillError> {
            let slash = to_cstring(std::ffi::OsStr::new("/"))?;
            Ok(Self {
                fd: open_dir_nofollow(flags::AT_FDCWD, &slash, "open filesystem root")?,
            })
        }

        pub fn open_dir_at(&self, name: &str) -> Result<Self, MediaSpillError> {
            let cname = to_cstring(std::ffi::OsStr::new(name))?;
            Ok(Self {
                fd: open_dir_nofollow(self.fd.as_raw_fd(), &cname, "open subdirectory")?,
            })
        }

        pub fn mkdir_and_open_dir_at(&self, name: &str) -> Result<Self, MediaSpillError> {
            let cname = to_cstring(std::ffi::OsStr::new(name))?;
            let mode: ModeT = 0o700;
            // SAFETY: `self.fd` is a valid open directory fd and `cname` is NUL-terminated.
            let rc = unsafe { mkdirat(self.fd.as_raw_fd(), cname.as_ptr(), mode) };
            if rc < 0 {
                let err = io::Error::last_os_error();
                if err.kind() != ErrorKind::AlreadyExists {
                    return Err(map_open_err(err, "create subdirectory"));
                }
            }
            self.open_dir_at(name)
        }

        /// Returns this directory descriptor's kernel `(dev, ino)` identity via `fstat`.
        pub fn dir_identity(&self) -> Result<FileIdentity, MediaSpillError> {
            let dot = self.open_dir_at(".")?;
            let meta = File::from(dot.fd)
                .metadata()
                .map_err(|e| MediaSpillError::Io {
                    reason: format!("stat directory descriptor: {}", e.kind()),
                })?;
            if !meta.file_type().is_dir() {
                return Err(MediaSpillError::PathEscape {
                    reason: "directory descriptor is not a directory".into(),
                });
            }
            Ok(FileIdentity {
                dev: meta.dev(),
                ino: meta.ino(),
            })
        }

        /// Verifies that this directory is owned by the current effective UID and has exact mode
        /// `0o700`, enforcing an exclusive staging boundary.
        pub fn verify_owner_only_dir(&self) -> Result<(), MediaSpillError> {
            let dot = self.open_dir_at(".")?;
            let meta = File::from(dot.fd)
                .metadata()
                .map_err(|e| MediaSpillError::Io {
                    reason: format!("stat staging directory: {}", e.kind()),
                })?;
            if !meta.file_type().is_dir() {
                return Err(MediaSpillError::PathEscape {
                    reason: "staging boundary is not a directory".into(),
                });
            }
            if meta.uid() != current_euid() || (meta.mode() & 0o777) != 0o700 {
                return Err(MediaSpillError::PathEscape {
                    reason: "staging directory has unsafe ownership or permissions".into(),
                });
            }
            Ok(())
        }

        /// Acquires an exclusive advisory `flock` on this directory inode so concurrent
        /// publications targeting the same destination directory serialize across cache roots.
        pub fn lock_exclusive(&self) -> Result<DirLockGuard, MediaSpillError> {
            self.lock_dir(flags::LOCK_EX, "lock destination directory exclusively")
        }

        /// Acquires a shared advisory `flock` on this directory inode so readers block until any
        /// in-flight publication finishes post-rename verification or rollback.
        pub fn lock_shared(&self) -> Result<DirLockGuard, MediaSpillError> {
            self.lock_dir(flags::LOCK_SH, "lock destination directory shared")
        }

        fn lock_dir(&self, op: c_int, what: &str) -> Result<DirLockGuard, MediaSpillError> {
            let dot = to_cstring(std::ffi::OsStr::new("."))?;
            let open_flags = flags::O_RDONLY
                | flags::O_DIRECTORY
                | flags::O_NOFOLLOW
                | flags::O_NONBLOCK
                | flags::O_CLOEXEC;
            // SAFETY: `self.fd` is a valid open directory fd and `dot` is NUL-terminated.
            let raw = unsafe { openat(self.fd.as_raw_fd(), dot.as_ptr(), open_flags) };
            if raw < 0 {
                return Err(map_open_err(io::Error::last_os_error(), "open lock dir"));
            }
            // SAFETY: `raw` is a freshly opened valid descriptor owned by us.
            let lock_fd = unsafe { OwnedFd::from_raw_fd(raw) };
            loop {
                // SAFETY: `lock_fd` is a valid open directory fd (not O_PATH).
                let rc = unsafe { flock(lock_fd.as_raw_fd(), op) };
                if rc == 0 {
                    return Ok(DirLockGuard { fd: lock_fd });
                }
                let err = io::Error::last_os_error();
                if err.kind() == ErrorKind::Interrupted {
                    continue;
                }
                return Err(MediaSpillError::Io {
                    reason: format!("{what}: {}", err.kind()),
                });
            }
        }

        /// Atomically creates a hardlink in `dest_dir / new_name` referring to `self / old_name`.
        /// Returns `Ok(true)` if created, `Ok(false)` if `new_name` already exists (`EEXIST`), or
        /// `Err` on any other kernel error.
        pub fn link_at_exclusive(
            &self,
            old_name: &str,
            dest_dir: &DirFd,
            new_name: &str,
        ) -> Result<bool, MediaSpillError> {
            let cold = to_cstring(std::ffi::OsStr::new(old_name))?;
            let cnew = to_cstring(std::ffi::OsStr::new(new_name))?;
            // SAFETY: both directory fds are valid and both strings are NUL-terminated.
            let rc = unsafe {
                linkat(
                    self.fd.as_raw_fd(),
                    cold.as_ptr(),
                    dest_dir.fd.as_raw_fd(),
                    cnew.as_ptr(),
                    0,
                )
            };
            if rc < 0 {
                let err = io::Error::last_os_error();
                if err.kind() == ErrorKind::AlreadyExists {
                    return Ok(false);
                }
                return Err(map_open_err(err, "backup linkat"));
            }
            Ok(true)
        }

        pub fn create_exclusive_rw_file_at(
            &self,
            name: &str,
        ) -> Result<Option<(File, FileIdentity)>, MediaSpillError> {
            let cname = to_cstring(std::ffi::OsStr::new(name))?;
            let open_flags = flags::O_RDWR
                | flags::O_CREAT
                | flags::O_EXCL
                | flags::O_NOFOLLOW
                | flags::O_CLOEXEC;
            // C variadic argument promotion promotes `mode_t` to `c_uint`.
            let mode: c_uint = 0o600;
            // SAFETY: `self.fd` is a valid open directory fd; variadic `mode` matches POSIX openat.
            let raw = unsafe { openat(self.fd.as_raw_fd(), cname.as_ptr(), open_flags, mode) };
            if raw < 0 {
                let err = io::Error::last_os_error();
                if err.kind() == ErrorKind::AlreadyExists {
                    return Ok(None);
                }
                return Err(map_open_err(err, "create staging file"));
            }
            // SAFETY: `raw` is a freshly returned valid file descriptor.
            let file = File::from(unsafe { OwnedFd::from_raw_fd(raw) });
            let meta = file.metadata().map_err(|e| MediaSpillError::Io {
                reason: format!("stat staging file: {}", e.kind()),
            })?;
            if !meta.file_type().is_file()
                || meta.uid() != current_euid()
                || (meta.mode() & 0o077) != 0
                || meta.nlink() != 1
            {
                return Err(MediaSpillError::PathEscape {
                    reason: "staging file failed owner/mode/regular-file check".into(),
                });
            }
            Ok(Some((
                file,
                FileIdentity {
                    dev: meta.dev(),
                    ino: meta.ino(),
                },
            )))
        }

        /// Opens `name` inside `self` with `O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC` (so
        /// FIFOs never block) and validates that the opened descriptor is a regular file.
        pub fn open_readonly_file_at(
            &self,
            name: &str,
        ) -> Result<(File, u64, FileIdentity), MediaSpillError> {
            let cname = to_cstring(std::ffi::OsStr::new(name))?;
            let open_flags =
                flags::O_RDONLY | flags::O_NOFOLLOW | flags::O_NONBLOCK | flags::O_CLOEXEC;
            // SAFETY: `self.fd` is a valid open directory fd and `cname` is NUL-terminated.
            let raw = unsafe { openat(self.fd.as_raw_fd(), cname.as_ptr(), open_flags) };
            if raw < 0 {
                return Err(map_open_err(io::Error::last_os_error(), "open pinned file"));
            }
            // SAFETY: `raw` is a freshly returned valid file descriptor.
            let file = File::from(unsafe { OwnedFd::from_raw_fd(raw) });
            let meta = file.metadata().map_err(|e| MediaSpillError::Io {
                reason: format!("stat pinned file: {}", e.kind()),
            })?;
            if !meta.file_type().is_file() {
                return Err(MediaSpillError::InvalidPath {
                    reason: "pinned target is not a regular file".into(),
                });
            }
            Ok((
                file,
                meta.len(),
                FileIdentity {
                    dev: meta.dev(),
                    ino: meta.ino(),
                },
            ))
        }

        /// Probes `name` inside `self` non-blockingly with `O_NOFOLLOW` to confirm it is either
        /// absent or a regular file (rejecting symlinks, FIFOs, and directories).
        pub fn verify_publish_slot(&self, name: &str) -> Result<(), MediaSpillError> {
            match self.open_readonly_file_at(name) {
                Ok(_) | Err(MediaSpillError::NotFound { .. }) => Ok(()),
                Err(err) => Err(err),
            }
        }

        /// Confirms `name` inside `self` resolves (non-blockingly, `O_NOFOLLOW`) to `expected`,
        /// returning the opened read-only descriptor.
        pub fn open_verified_entry(
            &self,
            name: &str,
            expected: FileIdentity,
        ) -> Result<(File, u64), MediaSpillError> {
            let (file, len, actual) = self.open_readonly_file_at(name)?;
            if actual != expected {
                return Err(MediaSpillError::PathEscape {
                    reason: "pinned file identity changed concurrently".into(),
                });
            }
            Ok((file, len))
        }

        pub fn rename_at(
            &self,
            old_name: &str,
            dest_dir: &DirFd,
            new_name: &str,
        ) -> Result<(), MediaSpillError> {
            let cold = to_cstring(std::ffi::OsStr::new(old_name))?;
            let cnew = to_cstring(std::ffi::OsStr::new(new_name))?;
            // SAFETY: both directory fds are valid and both strings are NUL-terminated.
            let rc = unsafe {
                renameat(
                    self.fd.as_raw_fd(),
                    cold.as_ptr(),
                    dest_dir.fd.as_raw_fd(),
                    cnew.as_ptr(),
                )
            };
            if rc < 0 {
                return Err(map_open_err(io::Error::last_os_error(), "atomic renameat"));
            }
            Ok(())
        }

        /// Unlinks `name` directly inside this owned staging directory (used strictly to clean up
        /// freshly created unique staging entries when post-creation verification fails).
        pub fn unlink_entry(&self, name: &str) {
            if let Ok(cname) = to_cstring(std::ffi::OsStr::new(name)) {
                // SAFETY: `self.fd` is a valid open directory fd and `cname` is NUL-terminated.
                let _ = unsafe { unlinkat(self.fd.as_raw_fd(), cname.as_ptr(), 0) };
            }
        }

        pub fn unlink_if_identity_matches(&self, name: &str, expected: FileIdentity) {
            if self.open_verified_entry(name, expected).is_err() {
                return;
            }
            self.unlink_entry(name);
        }
    }

    /// Seals `file` read-only (`0o400`) via `fchmod` and verifies owner, mode, and `nlink == 1`.
    pub fn seal_staged_file(file: &File) -> Result<(FileIdentity, u64), MediaSpillError> {
        let mode: ModeT = 0o400;
        // SAFETY: `file` holds a valid open file descriptor.
        let rc = unsafe { fchmod(file.as_raw_fd(), mode) };
        if rc < 0 {
            return Err(MediaSpillError::Io {
                reason: format!(
                    "seal staging file permissions: {}",
                    io::Error::last_os_error().kind()
                ),
            });
        }
        verify_sealed_fd(file)
    }

    /// RAII exclusive advisory lock guard released on drop.
    pub struct DirLockGuard {
        fd: OwnedFd,
    }

    impl Drop for DirLockGuard {
        fn drop(&mut self) {
            // SAFETY: `self.fd` is a valid open directory fd held by us.
            let _ = unsafe { flock(self.fd.as_raw_fd(), flags::LOCK_UN) };
        }
    }

    /// Verifies that `file` is an owner-only, read-only (`0o400`), single-link (`nlink == 1`)
    /// regular file.
    pub fn verify_sealed_fd(file: &File) -> Result<(FileIdentity, u64), MediaSpillError> {
        let meta = file.metadata().map_err(|e| MediaSpillError::Io {
            reason: format!("stat file descriptor: {}", e.kind()),
        })?;
        if !meta.file_type().is_file()
            || meta.uid() != current_euid()
            || (meta.mode() & 0o777) != 0o400
            || meta.nlink() != 1
        {
            return Err(MediaSpillError::PathEscape {
                reason: "staged file failed sealed regular-file invariants".into(),
            });
        }
        Ok((
            FileIdentity {
                dev: meta.dev(),
                ino: meta.ino(),
            },
            meta.len(),
        ))
    }

    /// Walks an absolute directory `path` strictly from `/` using `O_NOFOLLOW` and confirms its
    /// `(dev, ino)` matches `expected`, preventing `renameat` into a moved/replaced directory tree.
    pub fn verify_absolute_dir_identity(
        path: &Path,
        expected: FileIdentity,
    ) -> Result<(), MediaSpillError> {
        use std::path::Component;
        let mut cur = DirFd::open_fs_root()?;
        for comp in path.components() {
            match comp {
                Component::RootDir => {}
                Component::Normal(seg) => {
                    let s = seg.to_str().ok_or_else(|| MediaSpillError::InvalidPath {
                        reason: "non-UTF-8 directory segment".into(),
                    })?;
                    cur = cur.open_dir_at(s)?;
                }
                _ => {
                    return Err(MediaSpillError::PathEscape {
                        reason: "directory path contains non-normal component".into(),
                    });
                }
            }
        }
        if cur.dir_identity()? != expected {
            return Err(MediaSpillError::PathEscape {
                reason: "target parent directory no longer matches pinned root".into(),
            });
        }
        Ok(())
    }

    /// Walks an absolute `path` strictly from `/` using `O_NOFOLLOW | O_NONBLOCK` and verifies
    /// that the final regular file has identity `expected`.
    pub fn verify_absolute_path_identity(
        path: &Path,
        expected: FileIdentity,
    ) -> Result<(), MediaSpillError> {
        use std::path::Component;
        let mut parts = Vec::new();
        for comp in path.components() {
            match comp {
                Component::RootDir => {}
                Component::Normal(seg) => {
                    let s = seg.to_str().ok_or_else(|| MediaSpillError::InvalidPath {
                        reason: "non-UTF-8 path segment".into(),
                    })?;
                    parts.push(s);
                }
                _ => {
                    return Err(MediaSpillError::PathEscape {
                        reason: "published path contains non-normal component".into(),
                    });
                }
            }
        }
        let Some((leaf, parents)) = parts.split_last() else {
            return Err(MediaSpillError::InvalidPath {
                reason: "empty published path".into(),
            });
        };
        let mut cur = DirFd::open_fs_root()?;
        for seg in parents {
            cur = cur.open_dir_at(seg)?;
        }
        let (_file, _len) = cur.open_verified_entry(leaf, expected)?;
        Ok(())
    }
}

#[cfg(unix)]
pub(super) use unix_impl::{
    DirFd, seal_staged_file, verify_absolute_dir_identity, verify_absolute_path_identity,
    verify_sealed_fd,
};

#[cfg(not(unix))]
pub(super) use super::spill_dirfd_unsupported::{
    DirFd, seal_staged_file, verify_absolute_dir_identity, verify_absolute_path_identity,
    verify_sealed_fd,
};
