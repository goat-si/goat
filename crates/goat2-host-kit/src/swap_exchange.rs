//! Cross-OS (macOS / Linux) bundled atomic directory-exchange and dirfd-anchored manifest
//! verification helper. Runs before Tokio/logging/lockfiles in `goat2-host`, using `openat` +
//! `O_NOFOLLOW` + `fstat` (zero path-based traversal), full-tree second-pass metadata verification,
//! and atomic `renameatx_np` (macOS) / raw `SYS_renameat2` (`RENAME_EXCHANGE`, Linux glibc 2.28 safe).

pub const SWAP_EXCHANGE_FLAG: &str = "--internal-swap-exchange";
pub const SWAP_VERIFY_AND_EXCHANGE_FLAG: &str = "--internal-verify-and-exchange";
pub const SWAP_VERIFY_MANIFEST_FLAG: &str = "--internal-verify-manifest";

#[cfg(any(target_os = "linux", target_os = "macos"))]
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

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn maybe_run_from_args() -> Option<i32> {
    None
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod unix_impl {
    use sha2::{Digest, Sha256};
    use std::ffi::{CStr, CString, OsString};
    use std::io::Read;
    use std::os::fd::FromRawFd;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct StatStamp {
        dev: u64,
        ino: u64,
        size: i64,
        mode: u32,
        uid: u32,
        mtime_sec: i64,
        mtime_nsec: i64,
        ctime_sec: i64,
        ctime_nsec: i64,
    }

    impl StatStamp {
        // libc::stat field integer widths differ between macOS and Linux (e.g. st_dev i32 vs u64, st_mode u16 vs u32).
        #[allow(clippy::unnecessary_cast)]
        fn from_stat(st: &libc::stat) -> Self {
            Self {
                dev: st.st_dev as u64,
                ino: st.st_ino as u64,
                size: st.st_size as i64,
                mode: st.st_mode as u32,
                uid: st.st_uid as u32,
                mtime_sec: st.st_mtime as i64,
                mtime_nsec: st.st_mtime_nsec as i64,
                ctime_sec: st.st_ctime as i64,
                ctime_nsec: st.st_ctime_nsec as i64,
            }
        }
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum EntryKind {
        File,
        Dir(Vec<TreeSnapshotEntry>),
        Link(String),
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct TreeSnapshotEntry {
        name: Vec<u8>,
        stamp: StatStamp,
        kind: EntryKind,
    }

    fn open_dirfd_nofollow(parent: &Path) -> Option<libc::c_int> {
        let parent_c = CString::new(parent.as_os_str().as_bytes()).ok()?;
        // SAFETY: valid NUL-terminated path with O_NOFOLLOW | O_DIRECTORY | O_CLOEXEC.
        let fd = unsafe {
            libc::open(
                parent_c.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
            )
        };
        if fd < 0 { None } else { Some(fd) }
    }

    fn fstat_fd(fd: libc::c_int) -> Option<libc::stat> {
        // SAFETY: valid open file descriptor.
        unsafe {
            let mut st: libc::stat = std::mem::zeroed();
            if libc::fstat(fd, &mut st) == 0 {
                Some(st)
            } else {
                None
            }
        }
    }

    fn stat_at_nofollow(dirfd: libc::c_int, name: &CString) -> Option<libc::stat> {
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

    fn read_sorted_dir_names(dirfd: libc::c_int) -> Result<Vec<Vec<u8>>, ()> {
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
        // SAFETY: dirp is valid; rewind so repeated reads of the same open dirfd start at entry 0.
        unsafe { libc::rewinddir(dirp) };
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
        Ok(names)
    }

    fn sha256_and_fstat_reg_fd(
        fd: libc::c_int,
        expected_uid: libc::uid_t,
    ) -> Result<(String, StatStamp), ()> {
        // SAFETY: caller transfers ownership of an open descriptor.
        let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
        let st_before = fstat_fd(fd).ok_or(())?;
        if (st_before.st_mode & libc::S_IFMT) != libc::S_IFREG
            || st_before.st_uid != expected_uid
            || (st_before.st_mode & 0o022) != 0
        {
            return Err(());
        }
        let stamp_before = StatStamp::from_stat(&st_before);
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 65_536];
        let mut total_read: i64 = 0;
        loop {
            let n = file.read(&mut buf).map_err(|_| ())?;
            if n == 0 {
                break;
            }
            total_read += n as i64;
            hasher.update(&buf[..n]);
        }
        let st_after = fstat_fd(fd).ok_or(())?;
        let stamp_after = StatStamp::from_stat(&st_after);
        if stamp_after != stamp_before || total_read != stamp_before.size {
            return Err(());
        }
        Ok((format!("{:x}", hasher.finalize()), stamp_before))
    }

    fn walk_manifest_dirfd(
        dirfd: libc::c_int,
        rel: &str,
        expected_uid: libc::uid_t,
        lines: &mut Vec<String>,
    ) -> Result<Vec<TreeSnapshotEntry>, ()> {
        let names = read_sorted_dir_names(dirfd)?;
        let mut snapshot = Vec::with_capacity(names.len());

        for name_bytes in names {
            let name_str = std::str::from_utf8(&name_bytes).map_err(|_| ())?;
            let name_c = CString::new(name_bytes.as_slice()).map_err(|_| ())?;
            let child_rel = if rel.is_empty() {
                name_str.to_owned()
            } else {
                format!("{rel}/{name_str}")
            };
            let st_peek = stat_at_nofollow(dirfd, &name_c).ok_or(())?;
            let ftype = st_peek.st_mode & libc::S_IFMT;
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
                snapshot.push(TreeSnapshotEntry {
                    name: name_bytes,
                    stamp: StatStamp::from_stat(&st_peek),
                    kind: EntryKind::Link(target.to_owned()),
                });
            } else if ftype == libc::S_IFDIR {
                // Open with O_NOFOLLOW | O_DIRECTORY and verify owner/mode on the open fd itself.
                // SAFETY: openat on verified dirfd.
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
                let child_res = (|| -> Result<TreeSnapshotEntry, ()> {
                    let st_dir = fstat_fd(child_fd).ok_or(())?;
                    if (st_dir.st_mode & libc::S_IFMT) != libc::S_IFDIR
                        || st_dir.st_uid != expected_uid
                        || (st_dir.st_mode & 0o022) != 0
                    {
                        return Err(());
                    }
                    lines.push(format!("D\t{child_rel}\n"));
                    let children = walk_manifest_dirfd(child_fd, &child_rel, expected_uid, lines)?;
                    let st_dir_after = fstat_fd(child_fd).ok_or(())?;
                    let stamp = StatStamp::from_stat(&st_dir);
                    if StatStamp::from_stat(&st_dir_after) != stamp {
                        return Err(());
                    }
                    Ok(TreeSnapshotEntry {
                        name: name_bytes,
                        stamp,
                        kind: EntryKind::Dir(children),
                    })
                })();
                unsafe { libc::close(child_fd) };
                snapshot.push(child_res?);
            } else if ftype == libc::S_IFREG {
                // Open with O_NOFOLLOW and verify owner/mode/size/hash on the open fd itself.
                // SAFETY: openat on verified dirfd.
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
                let (digest, stamp) = sha256_and_fstat_reg_fd(file_fd, expected_uid)?;
                lines.push(format!("F\t{child_rel}\t{}\t{digest}\n", stamp.size));
                snapshot.push(TreeSnapshotEntry {
                    name: name_bytes,
                    stamp,
                    kind: EntryKind::File,
                });
            } else {
                return Err(());
            }
        }
        Ok(snapshot)
    }

    /// Second-pass dirfd-anchored metadata re-verification immediately before atomic exchange:
    /// confirms every directory's entry list and every file/dir/symlink's `(dev, ino, size, mode,
    /// uid, mtime, ctime)` match the exact snapshot hashed moments earlier.
    fn reverify_snapshot_dirfd(
        dirfd: libc::c_int,
        expected: &[TreeSnapshotEntry],
    ) -> Result<(), ()> {
        let names = read_sorted_dir_names(dirfd)?;
        if names.len() != expected.len() {
            return Err(());
        }
        for (name_bytes, exp) in names.iter().zip(expected.iter()) {
            if name_bytes != &exp.name {
                return Err(());
            }
            let name_c = CString::new(name_bytes.as_slice()).map_err(|_| ())?;
            let st = stat_at_nofollow(dirfd, &name_c).ok_or(())?;
            if StatStamp::from_stat(&st) != exp.stamp {
                return Err(());
            }
            match &exp.kind {
                EntryKind::File => {}
                EntryKind::Link(exp_target) => {
                    let mut lbuf = vec![0u8; 4096];
                    // SAFETY: valid dirfd, NUL-terminated name, writable buffer.
                    let n = unsafe {
                        libc::readlinkat(
                            dirfd,
                            name_c.as_ptr(),
                            lbuf.as_mut_ptr().cast(),
                            lbuf.len(),
                        )
                    };
                    if n <= 0 || (n as usize) >= lbuf.len() {
                        return Err(());
                    }
                    let target = std::str::from_utf8(&lbuf[..(n as usize)]).map_err(|_| ())?;
                    if target != exp_target {
                        return Err(());
                    }
                }
                EntryKind::Dir(children) => {
                    // SAFETY: openat on verified dirfd.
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
                    let res = (|| -> Result<(), ()> {
                        let st_fd = fstat_fd(child_fd).ok_or(())?;
                        if StatStamp::from_stat(&st_fd) != exp.stamp {
                            return Err(());
                        }
                        reverify_snapshot_dirfd(child_fd, children)
                    })();
                    unsafe { libc::close(child_fd) };
                    res?;
                }
            }
        }
        Ok(())
    }

    fn atomic_exchange_dirfd(
        dirfd: libc::c_int,
        new_c: &CString,
        target_c: &CString,
    ) -> libc::c_int {
        #[cfg(target_os = "macos")]
        {
            // SAFETY: valid open dirfd and verified non-symlink base names.
            unsafe {
                libc::renameatx_np(
                    dirfd,
                    new_c.as_ptr(),
                    dirfd,
                    target_c.as_ptr(),
                    libc::RENAME_SWAP,
                )
            }
        }
        #[cfg(target_os = "linux")]
        {
            const RENAME_EXCHANGE: libc::c_uint = 2;
            // SAFETY: valid open dirfd and verified non-symlink base names (glibc 2.28 safe).
            unsafe {
                libc::syscall(
                    libc::SYS_renameat2,
                    dirfd,
                    new_c.as_ptr(),
                    dirfd,
                    target_c.as_ptr(),
                    RENAME_EXCHANGE,
                ) as libc::c_int
            }
        }
    }

    pub(super) fn run_verify_and_exchange(args: &[OsString], do_exchange: bool) -> i32 {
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
        let (Some(new_parent), Some(target_parent)) = (new_path.parent(), target_path.parent())
        else {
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
            let Some(parent_st) = fstat_fd(dirfd) else {
                return 2;
            };
            // SAFETY: geteuid has no preconditions.
            let euid = unsafe { libc::geteuid() };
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
                let root_snapshot: Option<(StatStamp, Vec<TreeSnapshotEntry>)>;
                let file_stamp: Option<StatStamp>;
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
                    let Ok((digest, stamp)) = sha256_and_fstat_reg_fd(file_fd, euid) else {
                        return 10;
                    };
                    lines.push(format!("F\t.\t{}\t{digest}\n", stamp.size));
                    file_stamp = Some(stamp);
                    root_snapshot = None;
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
                    let res = (|| -> Result<(StatStamp, Vec<TreeSnapshotEntry>), ()> {
                        let st_root = fstat_fd(root_fd).ok_or(())?;
                        if (st_root.st_mode & libc::S_IFMT) != libc::S_IFDIR
                            || st_root.st_uid != euid
                            || (st_root.st_mode & 0o022) != 0
                        {
                            return Err(());
                        }
                        let children = walk_manifest_dirfd(root_fd, "", euid, &mut lines)?;
                        let st_root_after = fstat_fd(root_fd).ok_or(())?;
                        let stamp = StatStamp::from_stat(&st_root);
                        if StatStamp::from_stat(&st_root_after) != stamp {
                            return Err(());
                        }
                        Ok((stamp, children))
                    })();
                    unsafe { libc::close(root_fd) };
                    let Ok(snap) = res else {
                        return 11;
                    };
                    root_snapshot = Some(snap);
                    file_stamp = None;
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
                // Full-tree second-pass dirfd-anchored metadata re-verification right before exchange.
                let Some(st_after) = stat_at_nofollow(dirfd, &new_c) else {
                    return 14;
                };
                if st_after.st_dev != st_new.st_dev || st_after.st_ino != st_new.st_ino {
                    return 14;
                }
                if let Some(exp_file_stamp) = file_stamp
                    && StatStamp::from_stat(&st_after) != exp_file_stamp
                {
                    return 14;
                }
                if let Some((exp_root_stamp, children)) = root_snapshot {
                    if StatStamp::from_stat(&st_after) != exp_root_stamp {
                        return 14;
                    }
                    let root_fd2 = unsafe {
                        libc::openat(
                            dirfd,
                            new_c.as_ptr(),
                            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
                        )
                    };
                    if root_fd2 < 0 {
                        return 14;
                    }
                    let reverify = (|| -> Result<(), ()> {
                        let st_fd2 = fstat_fd(root_fd2).ok_or(())?;
                        if StatStamp::from_stat(&st_fd2) != exp_root_stamp {
                            return Err(());
                        }
                        reverify_snapshot_dirfd(root_fd2, &children)
                    })();
                    unsafe { libc::close(root_fd2) };
                    if reverify.is_err() {
                        return 14;
                    }
                }
            }
            if do_exchange && atomic_exchange_dirfd(dirfd, &new_c, &target_c) != 0 {
                return 2;
            }
            0
        })();
        unsafe { libc::close(dirfd) };
        rc
    }

    pub(super) fn run_internal_swap_exchange(args: &[OsString]) -> i32 {
        if args.len() != 2 {
            return 2;
        }
        let forwarded = [
            args[0].clone(),
            args[1].clone(),
            OsString::new(),
            OsString::new(),
        ];
        run_verify_and_exchange(&forwarded, true)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::os::unix::fs::MetadataExt;

        fn compute_expected_manifest(root: &Path) -> String {
            let mut lines = Vec::new();
            let fd = open_dirfd_nofollow(root).expect("open root");
            // SAFETY: geteuid has no preconditions.
            let euid = unsafe { libc::geteuid() };
            let _ = walk_manifest_dirfd(fd, "", euid, &mut lines).expect("walk");
            unsafe { libc::close(fd) };
            let mut all = Sha256::new();
            for line in &lines {
                all.update(line.as_bytes());
            }
            format!("{:x}", all.finalize())
        }

        #[test]
        fn verify_and_exchange_swaps_intact_tree_and_rejects_nested_tampering() {
            let tmp = tempfile::tempdir().expect("tempdir");
            let new_dir = tmp.path().join("new.app");
            let target_dir = tmp.path().join("GOAT 2.app");
            std::fs::create_dir_all(new_dir.join("Contents/MacOS")).unwrap();
            std::fs::create_dir_all(target_dir.join("Contents/MacOS")).unwrap();
            std::fs::write(new_dir.join("Contents/MacOS/GOAT 2"), b"v2-binary").unwrap();
            std::fs::write(target_dir.join("Contents/MacOS/GOAT 2"), b"v1-binary").unwrap();

            let meta = std::fs::symlink_metadata(&new_dir).unwrap();
            let devino = format!("{}:{}", meta.dev(), meta.ino());
            let manifest = compute_expected_manifest(&new_dir);

            // Tamper a nested file -> must abort with exit 13 and leave target untouched.
            std::fs::write(new_dir.join("Contents/MacOS/GOAT 2"), b"tampered!").unwrap();
            let rc_tampered = run_verify_and_exchange(
                &[
                    new_dir.as_os_str().to_os_string(),
                    target_dir.as_os_str().to_os_string(),
                    OsString::from(&devino),
                    OsString::from(&manifest),
                ],
                true,
            );
            assert_eq!(rc_tampered, 13);
            assert_eq!(
                std::fs::read(target_dir.join("Contents/MacOS/GOAT 2")).unwrap(),
                b"v1-binary"
            );

            // Restore authentic bytes -> verify + atomic exchange succeeds cleanly.
            std::fs::write(new_dir.join("Contents/MacOS/GOAT 2"), b"v2-binary").unwrap();
            let rc_ok = run_verify_and_exchange(
                &[
                    new_dir.as_os_str().to_os_string(),
                    target_dir.as_os_str().to_os_string(),
                    OsString::from(&devino),
                    OsString::from(&manifest),
                ],
                true,
            );
            assert_eq!(rc_ok, 0);
            assert_eq!(
                std::fs::read(target_dir.join("Contents/MacOS/GOAT 2")).unwrap(),
                b"v2-binary"
            );
            assert_eq!(
                std::fs::read(new_dir.join("Contents/MacOS/GOAT 2")).unwrap(),
                b"v1-binary"
            );
        }

        #[test]
        fn reverify_snapshot_detects_nested_file_mutation_after_hash() {
            let tmp = tempfile::tempdir().expect("tempdir");
            let root = tmp.path().join("staged.app");
            std::fs::create_dir_all(root.join("Contents/Resources")).unwrap();
            let nested = root.join("Contents/Resources/app.asar");
            std::fs::write(&nested, b"authentic-asar").unwrap();

            let root_fd = open_dirfd_nofollow(&root).expect("open root");
            // SAFETY: geteuid has no preconditions.
            let euid = unsafe { libc::geteuid() };
            let mut lines = Vec::new();
            let snap = walk_manifest_dirfd(root_fd, "", euid, &mut lines).expect("walk");
            assert!(reverify_snapshot_dirfd(root_fd, &snap).is_ok());

            // Mutate nested file with same byte length -> ctime/mtime/ino change caught immediately.
            std::fs::write(&nested, b"mutated!!-asar").unwrap();
            assert!(reverify_snapshot_dirfd(root_fd, &snap).is_err());
            unsafe { libc::close(root_fd) };
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
use unix_impl::{run_internal_swap_exchange, run_verify_and_exchange};
