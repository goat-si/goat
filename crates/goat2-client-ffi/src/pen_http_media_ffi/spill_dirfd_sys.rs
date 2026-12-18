//! Platform-specific Unix POSIX `*at` flags, `mode_t` ABI alias, and `extern "C"` declarations
//! for `spill_dirfd`. Verified against `libc` in unit tests on every Unix target.

#![cfg(unix)]

use std::ffi::{c_char, c_int};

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
    pub const O_SEARCH: c_int = 0x4000_0000 | O_DIRECTORY;
    pub const LOCK_SH: c_int = 1;
    pub const LOCK_EX: c_int = 2;
    pub const LOCK_UN: c_int = 8;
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
    pub const O_PATH: c_int = 0o10_000_000;
    pub const LOCK_SH: c_int = 1;
    pub const LOCK_EX: c_int = 2;
    pub const LOCK_UN: c_int = 8;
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
    pub(super) fn openat(dirfd: c_int, pathname: *const c_char, flags: c_int, ...) -> c_int;
    pub(super) fn mkdirat(dirfd: c_int, pathname: *const c_char, mode: ModeT) -> c_int;
    pub(super) fn unlinkat(dirfd: c_int, pathname: *const c_char, flags: c_int) -> c_int;
    pub(super) fn renameat(
        olddirfd: c_int,
        oldpath: *const c_char,
        newdirfd: c_int,
        newpath: *const c_char,
    ) -> c_int;
    pub(super) fn linkat(
        olddirfd: c_int,
        oldpath: *const c_char,
        newdirfd: c_int,
        newpath: *const c_char,
        flags: c_int,
    ) -> c_int;
    pub(super) fn flock(fd: c_int, operation: c_int) -> c_int;
    pub(super) fn fchmod(fd: c_int, mode: ModeT) -> c_int;
    pub(super) fn geteuid() -> u32;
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
        #[cfg(any(target_os = "linux", target_os = "android"))]
        assert_eq!(flags::O_PATH, libc::O_PATH);
        assert_eq!(flags::LOCK_SH, libc::LOCK_SH);
        assert_eq!(flags::LOCK_EX, libc::LOCK_EX);
        assert_eq!(flags::LOCK_UN, libc::LOCK_UN);
        assert_eq!(flags::ELOOP, libc::ELOOP);
        assert_eq!(flags::ENOTDIR, libc::ENOTDIR);
    }
}
