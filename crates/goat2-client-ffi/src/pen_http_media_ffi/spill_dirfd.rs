//! Descriptor-pinned directory operations (`DirFd`) with `O_NOFOLLOW` / `O_NONBLOCK` / `*at`
//! kernel confinement.
//!
//! On Unix (Linux, Android, macOS, iOS), every root walk, subdirectory walk, staging creation,
//! ownership/mode check, read-only seal, non-blocking identity probe, atomic `renameat`, and
//! cleanup executes relative to pinned kernel `OwnedFd` descriptors. Non-Unix targets explicitly
//! fail closed rather than silently degrading confinement guarantees.

use std::fs::File;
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
    use std::io::{self, ErrorKind};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        all(target_os = "android", target_pointer_width = "32")
    ))]
    pub(super) type ModeT = u16;
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        all(target_os = "android", target_pointer_width = "32")
    )))]
    pub(super) type ModeT = u32;

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    pub(super) mod flags {
        use std::ffi::c_int;
        pub const AT_FDCWD: c_int = -2;
        pub const O_RDONLY: c_int = 0x0000;
        pub const O_RDWR: c_int = 0x0002;
        pub const O_NONBLOCK: c_int = 0x0004;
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
        pub const O_NONBLOCK: c_int = 0o4000;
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
        fn mkdirat(dirfd: c_int, pathname: *const c_char, mode: ModeT) -> c_int;
        fn unlinkat(dirfd: c_int, pathname: *const c_char, flags: c_int) -> c_int;
        fn renameat(
            olddirfd: c_int,
            oldpath: *const c_char,
            newdirfd: c_int,
            newpath: *const c_char,
        ) -> c_int;
        fn fchmod(fd: c_int, mode: ModeT) -> c_int;
        fn geteuid() -> u32;
    }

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
        let open_flags = flags::O_RDONLY
            | flags::O_DIRECTORY
            | flags::O_NOFOLLOW
            | flags::O_NONBLOCK
            | flags::O_CLOEXEC;
        // SAFETY: `dirfd` is AT_FDCWD or a valid open directory fd; `cpath` is NUL-terminated.
        let raw = unsafe { openat(dirfd, cpath.as_ptr(), open_flags) };
        if raw >= 0 {
            // SAFETY: `raw` is a freshly returned valid file descriptor owned exclusively by us.
            return Ok(unsafe { OwnedFd::from_raw_fd(raw) });
        }
        let err = io::Error::last_os_error();
        // On Linux, `openat(..., O_DIRECTORY | O_NOFOLLOW)` on a symlink returns `ENOTDIR` rather
        // than `ELOOP`. Re-probe with `O_NONBLOCK | O_NOFOLLOW` (never blocking on FIFOs) to
        // distinguish a symlink (`PathEscape`) from a regular/special file (`InvalidPath`).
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

        /// Verifies that this directory is owned by the current effective UID and has no group or
        /// world permissions (`mode & 0o077 == 0`), enforcing an exclusive staging boundary.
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
            if meta.uid() != current_euid() || (meta.mode() & 0o077) != 0 {
                return Err(MediaSpillError::PathEscape {
                    reason: "staging directory has unsafe ownership or permissions".into(),
                });
            }
            Ok(())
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

        pub fn unlink_if_identity_matches(&self, name: &str, expected: FileIdentity) {
            if self.open_verified_entry(name, expected).is_err() {
                return;
            }
            if let Ok(cname) = to_cstring(std::ffi::OsStr::new(name)) {
                // SAFETY: `self.fd` is a valid open directory fd and `cname` is NUL-terminated.
                let _ = unsafe { unlinkat(self.fd.as_raw_fd(), cname.as_ptr(), 0) };
            }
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

    /// Verifies that `file` is an owner-only, single-link (`nlink == 1`) regular file.
    pub fn verify_sealed_fd(file: &File) -> Result<(FileIdentity, u64), MediaSpillError> {
        let meta = file.metadata().map_err(|e| MediaSpillError::Io {
            reason: format!("stat file descriptor: {}", e.kind()),
        })?;
        if !meta.file_type().is_file()
            || meta.uid() != current_euid()
            || (meta.mode() & 0o077) != 0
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

    #[cfg(test)]
    mod tests {
        use super::{ModeT, flags};
        use std::any::TypeId;

        #[test]
        fn unix_open_flags_and_mode_t_match_platform_libc_exactly() {
            assert_eq!(TypeId::of::<ModeT>(), TypeId::of::<libc::mode_t>());
            assert_eq!(flags::AT_FDCWD, libc::AT_FDCWD);
            assert_eq!(flags::O_RDONLY, libc::O_RDONLY);
            assert_eq!(flags::O_RDWR, libc::O_RDWR);
            assert_eq!(flags::O_NONBLOCK, libc::O_NONBLOCK);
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
pub(super) use unix_impl::{
    DirFd, seal_staged_file, verify_absolute_path_identity, verify_sealed_fd,
};

#[cfg(not(unix))]
mod unsupported_impl {
    use super::*;

    #[derive(Debug)]
    pub struct DirFd;

    fn unsupported() -> MediaSpillError {
        MediaSpillError::InvalidConfig {
            reason: "OPT-15 descriptor-pinned media spill requires a Unix platform".into(),
        }
    }

    impl DirFd {
        pub fn open_fs_root() -> Result<Self, MediaSpillError> {
            Err(unsupported())
        }
        pub fn open_dir_at(&self, _name: &str) -> Result<Self, MediaSpillError> {
            Err(unsupported())
        }
        pub fn mkdir_and_open_dir_at(&self, _name: &str) -> Result<Self, MediaSpillError> {
            Err(unsupported())
        }
        pub fn verify_owner_only_dir(&self) -> Result<(), MediaSpillError> {
            Err(unsupported())
        }
        pub fn create_exclusive_rw_file_at(
            &self,
            _name: &str,
        ) -> Result<Option<(File, FileIdentity)>, MediaSpillError> {
            Err(unsupported())
        }
        pub fn open_readonly_file_at(
            &self,
            _name: &str,
        ) -> Result<(File, u64, FileIdentity), MediaSpillError> {
            Err(unsupported())
        }
        pub fn verify_publish_slot(&self, _name: &str) -> Result<(), MediaSpillError> {
            Err(unsupported())
        }
        pub fn open_verified_entry(
            &self,
            _name: &str,
            _expected: FileIdentity,
        ) -> Result<(File, u64), MediaSpillError> {
            Err(unsupported())
        }
        pub fn rename_at(
            &self,
            _old_name: &str,
            _dest_dir: &DirFd,
            _new_name: &str,
        ) -> Result<(), MediaSpillError> {
            Err(unsupported())
        }
        pub fn unlink_if_identity_matches(&self, _name: &str, _expected: FileIdentity) {}
    }

    pub fn seal_staged_file(_file: &File) -> Result<(FileIdentity, u64), MediaSpillError> {
        Err(unsupported())
    }

    pub fn verify_sealed_fd(_file: &File) -> Result<(FileIdentity, u64), MediaSpillError> {
        Err(unsupported())
    }

    pub fn verify_absolute_path_identity(
        _path: &Path,
        _expected: FileIdentity,
    ) -> Result<(), MediaSpillError> {
        Err(unsupported())
    }
}

#[cfg(not(unix))]
pub(super) use unsupported_impl::{
    DirFd, seal_staged_file, verify_absolute_path_identity, verify_sealed_fd,
};
