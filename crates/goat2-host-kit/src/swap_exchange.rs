//! L2 Linux bundled atomic directory-exchange helper (`--internal-swap-exchange <new> <target>`).
//! Runs before Tokio/logging/lockfiles in `goat2-host`, using `dirfd` + `O_NOFOLLOW` + raw
//! `SYS_renameat2` (`RENAME_EXCHANGE`, glibc 2.28 safe).

pub const SWAP_EXCHANGE_FLAG: &str = "--internal-swap-exchange";

#[cfg(target_os = "linux")]
pub fn maybe_run_from_args() -> Option<i32> {
    let mut argv = std::env::args_os().skip(1);
    if argv.next().as_deref() == Some(std::ffi::OsStr::new(SWAP_EXCHANGE_FLAG)) {
        let rest: Vec<std::ffi::OsString> = argv.collect();
        return Some(run_internal_swap_exchange(&rest));
    }
    None
}

#[cfg(not(target_os = "linux"))]
pub fn maybe_run_from_args() -> Option<i32> {
    None
}

#[cfg(target_os = "linux")]
fn run_internal_swap_exchange(args: &[std::ffi::OsString]) -> i32 {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    if args.len() != 2 {
        return 2;
    }
    let new_path = Path::new(&args[0]);
    let target_path = Path::new(&args[1]);
    if !new_path.is_absolute() || !target_path.is_absolute() {
        return 2;
    }
    let (Some(new_parent), Some(target_parent)) = (new_path.parent(), target_path.parent()) else {
        return 2;
    };
    if new_parent != target_parent {
        return 2;
    }
    let (Some(new_base), Some(target_base)) = (new_path.file_name(), target_path.file_name()) else {
        return 2;
    };
    let Ok(parent_c) = CString::new(new_parent.as_os_str().as_bytes()) else {
        return 2;
    };
    let Ok(new_c) = CString::new(new_base.as_bytes()) else {
        return 2;
    };
    let Ok(target_c) = CString::new(target_base.as_bytes()) else {
        return 2;
    };

    // SAFETY: valid nul-terminated paths and kernel fstatat/renameat2 syscalls only.
    unsafe {
        let dirfd = libc::open(
            parent_c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
        );
        if dirfd < 0 {
            return 1;
        }
        let mut st_new: libc::stat = std::mem::zeroed();
        let mut st_target: libc::stat = std::mem::zeroed();
        let ok_new = libc::fstatat(dirfd, new_c.as_ptr(), &mut st_new, libc::AT_SYMLINK_NOFOLLOW)
            == 0
            && (st_new.st_mode & libc::S_IFMT) != libc::S_IFLNK;
        let ok_target = libc::fstatat(
            dirfd,
            target_c.as_ptr(),
            &mut st_target,
            libc::AT_SYMLINK_NOFOLLOW,
        ) == 0
            && (st_target.st_mode & libc::S_IFMT) != libc::S_IFLNK;
        if !ok_new || !ok_target {
            libc::close(dirfd);
            return 1;
        }
        const RENAME_EXCHANGE: libc::c_uint = 2;
        let rc = libc::syscall(
            libc::SYS_renameat2,
            dirfd,
            new_c.as_ptr(),
            dirfd,
            target_c.as_ptr(),
            RENAME_EXCHANGE,
        );
        libc::close(dirfd);
        if rc == 0 { 0 } else { 1 }
    }
}
