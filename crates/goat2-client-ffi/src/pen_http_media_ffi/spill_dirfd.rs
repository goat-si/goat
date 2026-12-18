//! Descriptor-pinned directory operations (`DirFd`) with `O_NOFOLLOW` / `*at` kernel confinement.
//!
//! On Unix (Linux, Android, macOS, iOS), every directory walk, temp file creation, identity probe,
//! atomic rename, and cleanup executes relative to pinned kernel `OwnedFd` directory descriptors
//! using `openat` / `mkdirat` / `renameat` / `unlinkat`, eliminating pathname-resolution TOCTOU
//! races even if an attacker replaces `cache_root` or any ancestor directory concurrently.

use std::fs::File;
use std::io::{self, ErrorKind};
use std::path::Path;

use super::spill_types::MediaSpillError;

/// Kernel file identity used to bind verified content to the directory entry being published or
/// cleaned up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct FileIdentity {
    pub(super) dev: u64,
    pub(super) ino: u64,
}

#[cfg(unix)]
mod unix_impl {
    use super::*;
    use std::ffi::{CString, c_char, c_int, c_uint};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    pub(super) mod flags {
        use std::ffi::c_int;
        pub const AT_FDCWD: c_int = -2;
        pub const O_RDONLY: c_int = 0x0000;
        pub const O_RDWR: c_int = 0x0002;
        pub const O_CREAT: c_int = 0x0200;
        pub const O_EXCL: c_int = 0x0800;
        pub const O_NOFOLLOW: c_int = 0x0100;
        pub const O_DIRECTORY: c_int = 0x0010_0000;
        pub const O_CLOEXEC: c_int = 0x0100_0000;
        pub const ELOOP: c_int = 62;
        pub const ENOTDIR: c_int = 20;
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    pub(super) mod flags {
        use std::ffi::c_int;
        pub const AT_FDCWD: c_int = -100;
        pub const O_RDONLY: c_int = 0;
        pub const O_RDWR: c_int = 2;
        pub const O_CREAT: c_int = 0o100;
        pub const O_EXCL: c_int = 0o200;
        pub const O_CLOEXEC: c_int = 0o2_000_000;
        pub const ELOOP: c_int = 40;
        pub const ENOTDIR: c_int = 20;
        #[cfg(any(target_arch = "aarch64", target_arch = "arm"))]
        pub const O_DIRECTORY: c_int = 0o40_000;
        #[cfg(any(target_arch = "aarch64", target_arch = "arm"))]
        pub const O_NOFOLLOW: c_int = 0o100_000;
        #[cfg(not(any(target_arch = "aarch64", target_arch = "arm")))]
        pub const O_DIRECTORY: c_int = 0o200_000;
        #[cfg(not(any(target_arch = "aarch64", target_arch = "arm")))]
        pub const O_NOFOLLOW: c_int = 0o400_000;
    }

    unsafe extern "C" {
        fn openat(dirfd: c_int, pathname: *const c_char, flags: c_int, ...) -> c_int;
        fn mkdirat(dirfd: c_int, pathname: *const c_char, mode: c_uint) -> c_int;
        fn unlinkat(dirfd: c_int, pathname: *const c_char, flags: c_int) -> c_int;
        fn renameat(
            olddirfd: c_int,
            oldpath: *const c_char,
            newdirfd: c_int,
            newpath: *const c_char,
        ) -> c_int;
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
        let open_flags =
            flags::O_RDONLY | flags::O_DIRECTORY | flags::O_NOFOLLOW | flags::O_CLOEXEC;
        // SAFETY: `dirfd` is AT_FDCWD or a valid open directory fd; `cpath` is NUL-terminated.
        let raw = unsafe { openat(dirfd, cpath.as_ptr(), open_flags) };
        if raw >= 0 {
            // SAFETY: `raw` is a freshly returned valid file descriptor owned exclusively by us.
            return Ok(unsafe { OwnedFd::from_raw_fd(raw) });
        }
        let err = io::Error::last_os_error();
        // On Linux, `openat(..., O_DIRECTORY | O_NOFOLLOW)` on a symlink returns `ENOTDIR` rather
        // than `ELOOP`. Re-probe without `O_DIRECTORY` to distinguish a symlink (`PathEscape`)
        // from a regular file (`InvalidPath`).
        if err.raw_os_error() == Some(flags::ENOTDIR) {
            let probe_flags = flags::O_RDONLY | flags::O_NOFOLLOW | flags::O_CLOEXEC;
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
        pub fn open_root(path: &Path) -> Result<Self, MediaSpillError> {
            let cpath = to_cstring(path.as_os_str())?;
            Ok(Self {
                fd: open_dir_nofollow(flags::AT_FDCWD, &cpath, "open cache root")?,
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
            // SAFETY: `self.fd` is a valid open directory fd and `cname` is NUL-terminated.
            let rc = unsafe { mkdirat(self.fd.as_raw_fd(), cname.as_ptr(), 0o700) };
            if rc < 0 {
                let err = io::Error::last_os_error();
                if err.kind() != ErrorKind::AlreadyExists {
                    return Err(map_open_err(err, "create subdirectory"));
                }
            }
            // Re-open with O_DIRECTORY | O_NOFOLLOW to reject symlinks or non-directory races.
            self.open_dir_at(name)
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
            if !meta.file_type().is_file() {
                return Err(MediaSpillError::PathEscape {
                    reason: "staging entry is not a regular file".into(),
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

        pub fn open_readonly_file_at(
            &self,
            name: &str,
        ) -> Result<(File, u64, FileIdentity), MediaSpillError> {
            let cname = to_cstring(std::ffi::OsStr::new(name))?;
            let open_flags = flags::O_RDONLY | flags::O_NOFOLLOW | flags::O_CLOEXEC;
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

        /// Probes `name` inside `self` with `O_NOFOLLOW` to confirm it is either absent or a
        /// regular file (rejecting symlinks and directories).
        pub fn verify_publish_slot(&self, name: &str) -> Result<(), MediaSpillError> {
            match self.open_readonly_file_at(name) {
                Ok((_file, _len, _id)) => Ok(()),
                Err(MediaSpillError::NotFound { .. }) => Ok(()),
                Err(err) => Err(err),
            }
        }

        /// Confirms `name` inside `self` still resolves (with `O_NOFOLLOW`) to `expected`.
        pub fn verify_entry_identity(
            &self,
            name: &str,
            expected: FileIdentity,
        ) -> Result<(), MediaSpillError> {
            let (_file, _len, actual) = self.open_readonly_file_at(name)?;
            if actual != expected {
                return Err(MediaSpillError::PathEscape {
                    reason: "pinned file identity changed concurrently".into(),
                });
            }
            Ok(())
        }

        /// Atomically renames `old_name` in `self` to `new_name` in `dest_dir`.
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

        /// Confirms `self`'s kernel identity `(dev, ino)` matches `path`.
        pub fn matches_path(&self, path: &Path) -> Result<bool, MediaSpillError> {
            let other = Self::open_root(path)?;
            let my_meta = {
                // SAFETY: BorrowedFd is non-owning; duplicate via openat(".") to stat safely.
                let dot = self.open_dir_at(".")?;
                File::from(dot.fd)
                    .metadata()
                    .map_err(|e| MediaSpillError::Io {
                        reason: format!("stat root fd: {}", e.kind()),
                    })?
            };
            let other_meta = File::from(other.fd)
                .metadata()
                .map_err(|e| MediaSpillError::Io {
                    reason: format!("stat canonical root: {}", e.kind()),
                })?;
            Ok(my_meta.dev() == other_meta.dev() && my_meta.ino() == other_meta.ino())
        }

        /// Unlinks `name` inside `self` only if its current `O_NOFOLLOW` identity still matches
        /// `expected`, preventing deletion of a substituted foreign entry.
        pub fn unlink_if_identity_matches(&self, name: &str, expected: FileIdentity) {
            if self.verify_entry_identity(name, expected).is_err() {
                return;
            }
            if let Ok(cname) = to_cstring(std::ffi::OsStr::new(name)) {
                // SAFETY: `self.fd` is a valid open directory fd and `cname` is NUL-terminated.
                let _ = unsafe { unlinkat(self.fd.as_raw_fd(), cname.as_ptr(), 0) };
            }
        }
    }

    pub fn file_identity(file: &File) -> Result<(FileIdentity, u64), MediaSpillError> {
        let meta = file.metadata().map_err(|e| MediaSpillError::Io {
            reason: format!("stat file descriptor: {}", e.kind()),
        })?;
        if !meta.file_type().is_file() {
            return Err(MediaSpillError::PathEscape {
                reason: "file descriptor is not a regular file".into(),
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

    #[cfg(test)]
    mod tests {
        use super::flags;

        #[test]
        fn unix_open_flags_match_platform_libc_exactly() {
            assert_eq!(flags::AT_FDCWD, libc::AT_FDCWD);
            assert_eq!(flags::O_RDONLY, libc::O_RDONLY);
            assert_eq!(flags::O_RDWR, libc::O_RDWR);
            assert_eq!(flags::O_CREAT, libc::O_CREAT);
            assert_eq!(flags::O_EXCL, libc::O_EXCL);
            assert_eq!(flags::O_NOFOLLOW, libc::O_NOFOLLOW);
            assert_eq!(flags::O_DIRECTORY, libc::O_DIRECTORY);
            assert_eq!(flags::O_CLOEXEC, libc::O_CLOEXEC);
            assert_eq!(flags::ELOOP, libc::ELOOP);
            assert_eq!(flags::ENOTDIR, libc::ENOTDIR);
        }
    }
}

#[cfg(unix)]
pub(super) use unix_impl::{DirFd, file_identity};

#[cfg(not(unix))]
mod fallback_impl {
    use super::*;
    use std::fs::OpenOptions;
    use std::path::PathBuf;

    #[derive(Debug)]
    pub struct DirFd {
        path: PathBuf,
    }

    impl DirFd {
        pub fn open_root(path: &Path) -> Result<Self, MediaSpillError> {
            let meta = std::fs::symlink_metadata(path).map_err(|e| {
                if e.kind() == ErrorKind::NotFound {
                    MediaSpillError::NotFound {
                        reason: "open cache root: not found".into(),
                    }
                } else {
                    MediaSpillError::Io {
                        reason: format!("open cache root: {}", e.kind()),
                    }
                }
            })?;
            if meta.file_type().is_symlink() {
                return Err(MediaSpillError::PathEscape {
                    reason: "open cache root: symlink rejected".into(),
                });
            }
            if !meta.file_type().is_dir() {
                return Err(MediaSpillError::InvalidPath {
                    reason: "open cache root: not a directory".into(),
                });
            }
            Ok(Self {
                path: path.to_path_buf(),
            })
        }

        pub fn open_dir_at(&self, name: &str) -> Result<Self, MediaSpillError> {
            if name == "." {
                return Ok(Self {
                    path: self.path.clone(),
                });
            }
            Self::open_root(&self.path.join(name))
        }

        pub fn mkdir_and_open_dir_at(&self, name: &str) -> Result<Self, MediaSpillError> {
            let next = self.path.join(name);
            if let Err(e) = std::fs::create_dir(&next)
                && e.kind() != ErrorKind::AlreadyExists
            {
                return Err(MediaSpillError::Io {
                    reason: format!("create subdirectory: {}", e.kind()),
                });
            }
            Self::open_root(&next)
        }

        pub fn create_exclusive_rw_file_at(
            &self,
            name: &str,
        ) -> Result<Option<(File, FileIdentity)>, MediaSpillError> {
            let p = self.path.join(name);
            match OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&p)
            {
                Ok(file) => Ok(Some((file, FileIdentity { dev: 0, ino: 0 }))),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(None),
                Err(e) => Err(MediaSpillError::Io {
                    reason: format!("create staging file: {}", e.kind()),
                }),
            }
        }

        pub fn open_readonly_file_at(
            &self,
            name: &str,
        ) -> Result<(File, u64, FileIdentity), MediaSpillError> {
            let p = self.path.join(name);
            let meta = std::fs::symlink_metadata(&p).map_err(|e| {
                if e.kind() == ErrorKind::NotFound {
                    MediaSpillError::NotFound {
                        reason: "open pinned file: not found".into(),
                    }
                } else {
                    MediaSpillError::Io {
                        reason: format!("open pinned file: {}", e.kind()),
                    }
                }
            })?;
            if meta.file_type().is_symlink() {
                return Err(MediaSpillError::PathEscape {
                    reason: "open pinned file: symlink rejected".into(),
                });
            }
            if !meta.file_type().is_file() {
                return Err(MediaSpillError::InvalidPath {
                    reason: "pinned target is not a regular file".into(),
                });
            }
            let file = File::open(&p).map_err(|e| MediaSpillError::Io {
                reason: format!("open pinned file: {}", e.kind()),
            })?;
            let len = file.metadata().map(|m| m.len()).unwrap_or(meta.len());
            Ok((file, len, FileIdentity { dev: 0, ino: 0 }))
        }

        pub fn verify_publish_slot(&self, name: &str) -> Result<(), MediaSpillError> {
            match self.open_readonly_file_at(name) {
                Ok(_) | Err(MediaSpillError::NotFound { .. }) => Ok(()),
                Err(err) => Err(err),
            }
        }

        pub fn verify_entry_identity(
            &self,
            name: &str,
            _expected: FileIdentity,
        ) -> Result<(), MediaSpillError> {
            self.open_readonly_file_at(name).map(|_| ())
        }

        pub fn rename_at(
            &self,
            old_name: &str,
            dest_dir: &DirFd,
            new_name: &str,
        ) -> Result<(), MediaSpillError> {
            std::fs::rename(self.path.join(old_name), dest_dir.path.join(new_name)).map_err(|e| {
                MediaSpillError::Io {
                    reason: format!("atomic rename: {}", e.kind()),
                }
            })
        }

        pub fn matches_path(&self, _path: &Path) -> Result<bool, MediaSpillError> {
            Ok(true)
        }

        pub fn unlink_if_identity_matches(&self, name: &str, _expected: FileIdentity) {
            let _ = std::fs::remove_file(self.path.join(name));
        }
    }

    pub fn file_identity(file: &File) -> Result<(FileIdentity, u64), MediaSpillError> {
        let meta = file.metadata().map_err(|e| MediaSpillError::Io {
            reason: format!("stat file descriptor: {}", e.kind()),
        })?;
        Ok((FileIdentity { dev: 0, ino: 0 }, meta.len()))
    }
}

#[cfg(not(unix))]
pub(super) use fallback_impl::{DirFd, file_identity};
