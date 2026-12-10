//! L2 Linux bundled atomic directory-exchange and dirfd-anchored manifest verification helper.
//! Runs before Tokio/logging/lockfiles in `goat2-host`, using `dirfd` + `O_NOFOLLOW` + raw
//! `SYS_renameat2` (`RENAME_EXCHANGE`, glibc 2.28 safe).

pub const SWAP_EXCHANGE_FLAG: &str = "--internal-swap-exchange";
pub const SWAP_VERIFY_AND_EXCHANGE_FLAG: &str = "--internal-verify-and-exchange";
pub const SWAP_VERIFY_MANIFEST_FLAG: &str = "--internal-verify-manifest";

#[cfg(target_os = "linux")]
pub fn maybe_run_from_args() -> Option<i32> {
    let mut argv = std::env::args_os().skip(1);
    let flag = argv.next()?;
    let rest: Vec<std::ffi::OsString> = argv.collect();
    if flag == std::ffi::OsStr::new(SWAP_EXCHANGE_FLAG) {
        return Some(run_internal_swap_exchange(&rest));
    }
    if flag == std::ffi::OsStr::new(SWAP_VERIFY_AND_EXCHANGE_FLAG) {
        return Some(run_verify_and_exchange(&rest, true));
    }
    if flag == std::ffi::OsStr::new(SWAP_VERIFY_MANIFEST_FLAG) {
        return Some(run_verify_and_exchange(&rest, false));
    }
    None
}

#[cfg(not(target_os = "linux"))]
pub fn maybe_run_from_args() -> Option<i32> {
    None
}

#[cfg(target_os = "linux")]
fn open_dirfd_nofollow(parent: &std::path::Path) -> Option<libc::c_int> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let parent_c = CString::new(parent.as_os_str().as_bytes()).ok()?;
    // SAFETY: valid NUL-terminated path for open(2) with O_NOFOLLOW | O_DIRECTORY | O_CLOEXEC.
    let fd = unsafe {
        libc::open(
            parent_c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
        )
    };
    if fd < 0 { None } else { Some(fd) }
}

#[cfg(target_os = "linux")]
fn stat_at_nofollow(dirfd: libc::c_int, name: &std::ffi::CString) -> Option<libc::stat> {
    // SAFETY: valid dirfd and NUL-terminated entry name.
    unsafe {
        let mut st: libc::stat = std::mem::zeroed();
        if libc::fstatat(dirfd, name.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) == 0 {
            Some(st)
        } else {
            None
        }
    }
}

#[cfg(target_os = "linux")]
fn sha256_fd(fd: libc::c_int) -> Result<String, ()> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    use std::os::fd::FromRawFd;
    // SAFETY: caller transfers ownership of an open regular-file descriptor.
    let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65_536];
    loop {
        let n = file.read(&mut buf).map_err(|_| ())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

#[cfg(target_os = "linux")]
fn walk_manifest_dirfd(
    dirfd: libc::c_int,
    rel: &str,
    expected_uid: libc::uid_t,
    lines: &mut Vec<String>,
) -> Result<(), ()> {
    use std::ffi::{CStr, CString};
    // Duplicate dirfd so fdopendir owns its own descriptor while caller keeps dirfd.
    // SAFETY: duplicating an open directory fd.
    let dup_fd = unsafe { libc::fcntl(dirfd, libc::F_DUPFD_CLOEXEC, 0) };
    if dup_fd < 0 {
        return Err(());
    }
    // SAFETY: dup_fd is a valid open directory fd; closedir releases it.
    let dirp = unsafe { libc::fdopendir(dup_fd) };
    if dirp.is_null() {
        unsafe { libc::close(dup_fd) };
        return Err(());
    }
    let mut names: Vec<Vec<u8>> = Vec::new();
    loop {
        // SAFETY: dirp is valid until closedir below.
        let ent = unsafe { libc::readdir(dirp) };
        if ent.is_null() {
            break;
        }
        // SAFETY: d_name is NUL-terminated.
        let bytes = unsafe { CStr::from_ptr((*ent).d_name.as_ptr()).to_bytes() };
        if bytes == b"." || bytes == b".." {
            continue;
        }
        names.push(bytes.to_vec());
    }
    unsafe { libc::closedir(dirp) };
    names.sort();

    for name_bytes in names {
        let name_str = std::str::from_utf8(&name_bytes).map_err(|_| ())?;
        let name_c = CString::new(name_bytes.as_slice()).map_err(|_| ())?;
        let child_rel = if rel.is_empty() {
            name_str.to_owned()
        } else {
            format!("{rel}/{name_str}")
        };
        let st = stat_at_nofollow(dirfd, &name_c).ok_or(())?;
        let ftype = st.st_mode & libc::S_IFMT;
        if ftype == libc::S_IFLNK {
            let mut lbuf = vec![0u8; 4096];
            // SAFETY: valid dirfd, NUL-terminated name, writable buffer.
            let n = unsafe {
                libc::readlinkat(dirfd, name_c.as_ptr(), lbuf.as_mut_ptr().cast(), lbuf.len())
            };
            if n <= 0 || (n as usize) >= lbuf.len() {
                return Err(());
            }
            let target = std::str::from_utf8(&lbuf[..(n as usize)]).map_err(|_| ())?;
            if target.starts_with('/') {
                return Err(());
            }
            lines.push(format!("L\t{child_rel}\t{target}\n"));
        } else if ftype == libc::S_IFDIR {
            if st.st_uid != expected_uid || (st.st_mode & 0o022) != 0 {
                return Err(());
            }
            // SAFETY: openat with O_NOFOLLOW | O_DIRECTORY | O_CLOEXEC on verified directory.
            let child_fd = unsafe {
                libc::openat(
                    dirfd,
                    name_c.as_ptr(),
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
                )
            };
            if child_fd < 0 {
                return Err(());
            }
            lines.push(format!("D\t{child_rel}\n"));
            let res = walk_manifest_dirfd(child_fd, &child_rel, expected_uid, lines);
            unsafe { libc::close(child_fd) };
            res?;
        } else if ftype == libc::S_IFREG {
            if st.st_uid != expected_uid || (st.st_mode & 0o022) != 0 {
                return Err(());
            }
            // SAFETY: openat with O_NOFOLLOW | O_CLOEXEC on verified regular file.
            let file_fd = unsafe {
                libc::openat(
                    dirfd,
                    name_c.as_ptr(),
                    libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
                )
            };
            if file_fd < 0 {
                return Err(());
            }
            let digest = sha256_fd(file_fd)?;
            lines.push(format!("F\t{child_rel}\t{}\t{digest}\n", st.st_size));
        } else {
            return Err(());
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn run_verify_and_exchange(args: &[std::ffi::OsString], do_exchange: bool) -> i32 {
    use sha2::{Digest, Sha256};
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    if args.len() != 4 {
        return 2;
    }
    let new_path = Path::new(&args[0]);
    let target_path = Path::new(&args[1]);
    let exp_devino = args[2].to_string_lossy();
    let exp_manifest = args[3].to_string_lossy();
    if !new_path.is_absolute() || !target_path.is_absolute() {
        return 2;
    }
    let (Some(new_parent), Some(target_parent)) = (new_path.parent(), target_path.parent()) else {
        return 2;
    };
    if new_parent != target_parent {
        return 2;
    }
    let (Some(new_base), Some(target_base)) = (new_path.file_name(), target_path.file_name())
    else {
        return 2;
    };
    let (Ok(new_c), Ok(target_c)) = (
        CString::new(new_base.as_bytes()),
        CString::new(target_base.as_bytes()),
    ) else {
        return 2;
    };
    let Some(dirfd) = open_dirfd_nofollow(new_parent) else {
        return 1;
    };
    let rc = (|| -> i32 {
        // SAFETY: fstat on open parent dirfd and geteuid.
        let (parent_st, euid) = unsafe {
            let mut st: libc::stat = std::mem::zeroed();
            if libc::fstat(dirfd, &mut st) != 0 {
                return 2;
            }
            (st, libc::geteuid())
        };
        let pmode = parent_st.st_mode & 0o7777;
        if (pmode & 0o002) != 0 && (pmode & 0o1000) == 0 {
            return 4;
        }
        let Some(st_new) = stat_at_nofollow(dirfd, &new_c) else {
            return 5;
        };
        let Some(st_target) = stat_at_nofollow(dirfd, &target_c) else {
            return 5;
        };
        if (st_new.st_mode & libc::S_IFMT) == libc::S_IFLNK
            || (st_target.st_mode & libc::S_IFMT) == libc::S_IFLNK
        {
            return 6;
        }
        if st_new.st_uid != euid || (st_new.st_mode & 0o022) != 0 {
            return 7;
        }
        let actual_devino = format!("{}:{}", st_new.st_dev, st_new.st_ino);
        if !exp_devino.is_empty() && actual_devino != exp_devino {
            return 8;
        }
        if !exp_manifest.is_empty() {
            let mut lines: Vec<String> = Vec::new();
            let ftype = st_new.st_mode & libc::S_IFMT;
            if ftype == libc::S_IFREG {
                let file_fd = unsafe {
                    libc::openat(
                        dirfd,
                        new_c.as_ptr(),
                        libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
                    )
                };
                if file_fd < 0 {
                    return 9;
                }
                let Ok(digest) = sha256_fd(file_fd) else {
                    return 10;
                };
                lines.push(format!("F\t.\t{}\t{digest}\n", st_new.st_size));
            } else if ftype == libc::S_IFDIR {
                let root_fd = unsafe {
                    libc::openat(
                        dirfd,
                        new_c.as_ptr(),
                        libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
                    )
                };
                if root_fd < 0 {
                    return 9;
                }
                let res = walk_manifest_dirfd(root_fd, "", euid, &mut lines);
                unsafe { libc::close(root_fd) };
                if res.is_err() {
                    return 11;
                }
            } else {
                return 12;
            }
            let mut all = Sha256::new();
            for line in &lines {
                all.update(line.as_bytes());
            }
            if format!("{:x}", all.finalize()) != exp_manifest.as_ref() {
                return 13;
            }
            // Re-verify (dev, ino) right before exchange on the same dirfd.
            let Some(st_after) = stat_at_nofollow(dirfd, &new_c) else {
                return 14;
            };
            if st_after.st_dev != st_new.st_dev || st_after.st_ino != st_new.st_ino {
                return 14;
            }
        }
        if do_exchange {
            const RENAME_EXCHANGE: libc::c_uint = 2;
            // SAFETY: valid open dirfd and verified non-symlink base names.
            let ex = unsafe {
                libc::syscall(
                    libc::SYS_renameat2,
                    dirfd,
                    new_c.as_ptr(),
                    dirfd,
                    target_c.as_ptr(),
                    RENAME_EXCHANGE,
                )
            };
            if ex != 0 {
                return 15;
            }
        }
        0
    })();
    unsafe { libc::close(dirfd) };
    rc
}

#[cfg(target_os = "linux")]
fn run_internal_swap_exchange(args: &[std::ffi::OsString]) -> i32 {
    if args.len() != 2 {
        return 2;
    }
    let forwarded = [
        args[0].clone(),
        args[1].clone(),
        std::ffi::OsString::new(),
        std::ffi::OsString::new(),
    ];
    run_verify_and_exchange(&forwarded, true)
}
