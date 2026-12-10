//! Cross-OS (macOS / Linux) bundled atomic directory-exchange and dirfd-anchored manifest
//! verification helper. Runs before Tokio/logging/lockfiles in `goat2-host`, using `openat` +
//! `O_NOFOLLOW` + `fstat` (zero path-based traversal), a full-tree second pass that re-checks
//! metadata and re-hashes every file's content, and atomic `renameatx_np` (macOS) / raw
//! `SYS_renameat2` (`RENAME_EXCHANGE`, Linux glibc 2.28 safe).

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
        dev: libc::dev_t,
        ino: libc::ino_t,
        size: libc::off_t,
        mode: libc::mode_t,
        uid: libc::uid_t,
        mtime_sec: libc::time_t,
        mtime_nsec: libc::c_long,
        ctime_sec: libc::time_t,
        ctime_nsec: libc::c_long,
    }

    impl StatStamp {
        fn from_stat(st: &libc::stat) -> Self {
            Self {
                dev: st.st_dev,
                ino: st.st_ino,
                size: st.st_size,
                mode: st.st_mode,
                uid: st.st_uid,
                mtime_sec: st.st_mtime,
                mtime_nsec: st.st_mtime_nsec,
                ctime_sec: st.st_ctime,
                ctime_nsec: st.st_ctime_nsec,
            }
        }
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum EntryKind {
        /// Regular file with the SHA-256 digest of its content at first-pass time.
        File(String),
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
                    kind: EntryKind::File(digest),
                });
            } else {
                return Err(());
            }
        }
        Ok(snapshot)
    }

    /// Second-pass dirfd-anchored re-verification immediately before atomic exchange: confirms
    /// every directory's entry list and every file/dir/symlink's `(dev, ino, size, mode, uid,
    /// mtime, ctime)` match the snapshot taken moments earlier, and re-hashes every regular file.
    ///
    /// Metadata alone is not enough: an in-place rewrite of the same length keeps `dev`/`ino`/
    /// `size`, and on filesystems with coarse timestamps (ext3, many Linux kernels' jiffy-based
    /// file times, FAT, HFS+) it can land in the same mtime/ctime tick as the first pass, so the
    /// content digest is compared too.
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
                EntryKind::File(exp_digest) => {
                    // SAFETY: openat on verified dirfd with O_NOFOLLOW.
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
                    let (digest, stamp) = sha256_and_fstat_reg_fd(file_fd, exp.stamp.uid)?;
                    if stamp != exp.stamp || &digest != exp_digest {
                        return Err(());
                    }
                }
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
                let file_stamp: Option<(StatStamp, String)>;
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
                    file_stamp = Some((stamp, digest));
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
                if let Some((exp_file_stamp, exp_digest)) = file_stamp {
                    if StatStamp::from_stat(&st_after) != exp_file_stamp {
                        return 14;
                    }
                    // Re-hash: a same-length in-place rewrite can keep every stat field.
                    let file_fd2 = unsafe {
                        libc::openat(
                            dirfd,
                            new_c.as_ptr(),
                            libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
                        )
                    };
                    if file_fd2 < 0 {
                        return 14;
                    }
                    match sha256_and_fstat_reg_fd(file_fd2, euid) {
                        Ok((digest, stamp)) if stamp == exp_file_stamp && digest == exp_digest => {}
                        _ => return 14,
                    }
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
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        /// Sets explicit modes on every directory and regular file under `root` (root included),
        /// so test trees do not depend on the process umask (Debian/Ubuntu default to 0002, which
        /// makes `create_dir_all`/`fs::write` output group-writable and correctly refused).
        fn set_tree_modes(root: &Path, dir_mode: u32, file_mode: u32) {
            let meta = std::fs::symlink_metadata(root).unwrap();
            if meta.is_dir() {
                std::fs::set_permissions(root, std::fs::Permissions::from_mode(dir_mode)).unwrap();
                for entry in std::fs::read_dir(root).unwrap() {
                    set_tree_modes(&entry.unwrap().path(), dir_mode, file_mode);
                }
            } else if meta.is_file() {
                std::fs::set_permissions(root, std::fs::Permissions::from_mode(file_mode)).unwrap();
            }
        }

        fn walk_tree(root: &Path) -> Result<Vec<TreeSnapshotEntry>, ()> {
            let fd = open_dirfd_nofollow(root).expect("open root");
            // SAFETY: geteuid has no preconditions.
            let euid = unsafe { libc::geteuid() };
            let mut lines = Vec::new();
            let res = walk_manifest_dirfd(fd, "", euid, &mut lines);
            unsafe { libc::close(fd) };
            res
        }

        fn find_entry_mut<'a>(
            entries: &'a mut [TreeSnapshotEntry],
            path: &[&str],
        ) -> &'a mut TreeSnapshotEntry {
            let (first, rest) = path.split_first().expect("non-empty path");
            let entry = entries
                .iter_mut()
                .find(|e| e.name == first.as_bytes())
                .expect("entry present");
            if rest.is_empty() {
                return entry;
            }
            match &mut entry.kind {
                EntryKind::Dir(children) => find_entry_mut(children, rest),
                _ => panic!("not a directory"),
            }
        }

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
            set_tree_modes(&new_dir, 0o755, 0o644);
            set_tree_modes(&target_dir, 0o755, 0o644);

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
            set_tree_modes(&root, 0o755, 0o644);

            let root_fd = open_dirfd_nofollow(&root).expect("open root");
            // SAFETY: geteuid has no preconditions.
            let euid = unsafe { libc::geteuid() };
            let mut lines = Vec::new();
            let snap = walk_manifest_dirfd(root_fd, "", euid, &mut lines).expect("walk");
            assert!(reverify_snapshot_dirfd(root_fd, &snap).is_ok());

            // Mutate nested file in place with the same byte length. On coarse-timestamp
            // filesystems this can keep every stat field identical; the content re-hash catches it.
            std::fs::write(&nested, b"mutated!!-asar").unwrap();
            assert!(reverify_snapshot_dirfd(root_fd, &snap).is_err());
            unsafe { libc::close(root_fd) };
        }

        #[test]
        fn reverify_snapshot_detects_same_length_rewrite_with_identical_stat_stamp() {
            let tmp = tempfile::tempdir().expect("tempdir");
            let root = tmp.path().join("staged.app");
            std::fs::create_dir_all(root.join("Contents/Resources")).unwrap();
            let nested = root.join("Contents/Resources/app.asar");
            std::fs::write(&nested, b"authentic-asar").unwrap();
            set_tree_modes(&root, 0o755, 0o644);

            let mut snap = walk_tree(&root).expect("walk");
            std::fs::write(&nested, b"mutated!!-asar").unwrap();

            // Model the worst case deterministically: the rewrite landed in the same timestamp
            // tick, so the file's (dev, ino, size, mode, uid, mtime, ctime) equal the snapshot.
            let st = std::fs::symlink_metadata(&nested).unwrap();
            let entry = find_entry_mut(&mut snap, &["Contents", "Resources", "app.asar"]);
            assert_eq!(
                entry.stamp.ino,
                st.ino() as libc::ino_t,
                "rewrite kept the inode"
            );
            assert_eq!(
                entry.stamp.size,
                st.size() as libc::off_t,
                "rewrite kept the length"
            );
            entry.stamp.mtime_sec = st.mtime() as libc::time_t;
            entry.stamp.mtime_nsec = st.mtime_nsec() as libc::c_long;
            entry.stamp.ctime_sec = st.ctime() as libc::time_t;
            entry.stamp.ctime_nsec = st.ctime_nsec() as libc::c_long;

            let root_fd = open_dirfd_nofollow(&root).expect("open root");
            let res = reverify_snapshot_dirfd(root_fd, &snap);
            unsafe { libc::close(root_fd) };
            assert!(
                res.is_err(),
                "same-length same-stamp rewrite must be detected"
            );

            // Authentic content with the same stamp still verifies.
            std::fs::write(&nested, b"authentic-asar").unwrap();
            let st = std::fs::symlink_metadata(&nested).unwrap();
            let entry = find_entry_mut(&mut snap, &["Contents", "Resources", "app.asar"]);
            entry.stamp.mtime_sec = st.mtime() as libc::time_t;
            entry.stamp.mtime_nsec = st.mtime_nsec() as libc::c_long;
            entry.stamp.ctime_sec = st.ctime() as libc::time_t;
            entry.stamp.ctime_nsec = st.ctime_nsec() as libc::c_long;
            let root_fd = open_dirfd_nofollow(&root).expect("open root");
            let res = reverify_snapshot_dirfd(root_fd, &snap);
            unsafe { libc::close(root_fd) };
            assert!(res.is_ok());
        }

        #[test]
        fn verify_manifest_single_file_root_hashes_content() {
            let tmp = tempfile::tempdir().expect("tempdir");
            let new_file = tmp.path().join("new.AppImage");
            let target_file = tmp.path().join("GOAT 2.AppImage");
            std::fs::write(&new_file, b"v2-appimage").unwrap();
            std::fs::write(&target_file, b"v1-appimage").unwrap();
            set_tree_modes(&new_file, 0o755, 0o755);
            let digest = format!("{:x}", Sha256::digest(b"v2-appimage"));
            let manifest = format!(
                "{:x}",
                Sha256::digest(format!("F\t.\t{}\t{digest}\n", b"v2-appimage".len()).as_bytes())
            );
            let args = |m: &str| {
                [
                    new_file.as_os_str().to_os_string(),
                    target_file.as_os_str().to_os_string(),
                    OsString::new(),
                    OsString::from(m),
                ]
            };
            assert_eq!(run_verify_and_exchange(&args(&manifest), false), 0);
            std::fs::write(&new_file, b"v2-tampered").unwrap();
            assert_eq!(run_verify_and_exchange(&args(&manifest), false), 13);
        }

        #[test]
        fn walk_rejects_group_or_world_writable_nested_entries() {
            let tmp = tempfile::tempdir().expect("tempdir");
            let root = tmp.path().join("staged.app");
            std::fs::create_dir_all(root.join("Contents/Resources")).unwrap();
            let nested_dir = root.join("Contents/Resources");
            let nested_file = nested_dir.join("app.asar");
            std::fs::write(&nested_file, b"authentic-asar").unwrap();
            set_tree_modes(&root, 0o755, 0o644);
            assert!(walk_tree(&root).is_ok());

            for mode in [0o775, 0o757] {
                std::fs::set_permissions(&nested_dir, std::fs::Permissions::from_mode(mode))
                    .unwrap();
                assert!(
                    walk_tree(&root).is_err(),
                    "dir mode {mode:o} must be refused"
                );
            }
            std::fs::set_permissions(&nested_dir, std::fs::Permissions::from_mode(0o755)).unwrap();

            for mode in [0o664, 0o646] {
                std::fs::set_permissions(&nested_file, std::fs::Permissions::from_mode(mode))
                    .unwrap();
                assert!(
                    walk_tree(&root).is_err(),
                    "file mode {mode:o} must be refused"
                );
            }
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
use unix_impl::{run_internal_swap_exchange, run_verify_and_exchange};
