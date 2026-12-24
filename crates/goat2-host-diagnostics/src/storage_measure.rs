//! Read-only logical file sizes in known host-owned roots. Sizes include shared clone blocks;
//! they do not imply that any space can be recovered.
use std::{collections::BTreeMap, ffi::OsString, fs::File, time::Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Category {
    Threads,
    Assets,
    Logs,
    Temp,
    Index,
    Keys,
    Worktrees,
    Caches,
    VoiceModels,
    Models,
    Recovery,
}
impl Category {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Threads => "threads",
            Self::Assets => "assets",
            Self::Logs => "logs",
            Self::Temp => "temp",
            Self::Index => "index",
            Self::Keys => "keys",
            Self::Worktrees => "worktrees",
            Self::Caches => "caches",
            Self::VoiceModels => "voice_models",
            Self::Models => "models",
            Self::Recovery => "recovery",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanStatus {
    Complete,
    Partial,
    Unsupported,
}
#[derive(Debug, Clone, Copy)]
pub struct ScanLimits {
    pub max_entries: usize,
    pub max_depth: usize,
    pub deadline: Instant,
}
#[derive(Debug)]
pub struct Measurement {
    pub status: ScanStatus,
    pub categories: BTreeMap<Category, u64>,
    /// Each thread includes its blobs; these totals overlap category totals, not each other.
    pub threads: BTreeMap<OsString, u64>,
    pub visited_entries: usize,
    /// Logical sizes cannot establish reclaimable disk blocks.
    pub recoverable_bytes: Option<u64>,
}
impl Measurement {
    pub fn total_bytes(&self) -> u64 {
        self.categories
            .values()
            .copied()
            .fold(0, u64::saturating_add)
    }
    fn new(status: ScanStatus) -> Self {
        Self {
            status,
            categories: BTreeMap::new(),
            threads: BTreeMap::new(),
            visited_entries: 0,
            recoverable_bytes: None,
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn scan(_root: &File, _limits: ScanLimits) -> Measurement {
    Measurement::new(ScanStatus::Unsupported)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn scan(root: &File, limits: ScanLimits) -> Measurement {
    unix::scan(root, limits)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod unix {
    use super::*;
    use std::{
        ffi::{CStr, OsStr},
        io,
        os::{
            fd::{AsRawFd, FromRawFd, OwnedFd},
            unix::ffi::OsStrExt,
        },
    };

    struct Stream(*mut libc::DIR);
    impl Drop for Stream {
        fn drop(&mut self) {
            unsafe {
                libc::closedir(self.0);
            }
        }
    }
    fn stat(fd: libc::c_int) -> io::Result<libc::stat> {
        let mut s = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstat(fd, &mut s) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(s)
    }
    // Resolve each name from its opened parent. NO_XDEV rejects bind mounts even
    // when st_dev and inode are identical; failure never falls back to openat.
    fn open_confined(fd: libc::c_int, name: &CStr, flags: libc::c_int) -> io::Result<OwnedFd> {
        #[cfg(test)]
        if let Some(errno) = DENY.with(|d| {
            let d = d.borrow();
            d.0.iter().any(|n| n == name.to_bytes()).then_some(d.1)
        }) {
            return Err(io::Error::from_raw_os_error(errno));
        }
        #[cfg(target_os = "linux")]
        {
            #[repr(C)]
            struct OpenHow {
                flags: u64,
                mode: u64,
                resolve: u64,
            }
            const RESOLVE_NO_XDEV: u64 = 0x01;
            const RESOLVE_NO_SYMLINKS: u64 = 0x04;
            let how = OpenHow {
                flags: (flags | libc::O_CLOEXEC | libc::O_NOFOLLOW) as u64,
                mode: 0,
                resolve: RESOLVE_NO_XDEV | RESOLVE_NO_SYMLINKS,
            };
            let child = unsafe {
                libc::syscall(
                    libc::SYS_openat2,
                    fd,
                    name.as_ptr(),
                    &how,
                    std::mem::size_of::<OpenHow>(),
                )
            };
            if child < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(unsafe { OwnedFd::from_raw_fd(child as libc::c_int) })
        }
        #[cfg(target_os = "macos")]
        {
            let child = unsafe {
                libc::openat(
                    fd,
                    name.as_ptr(),
                    flags | libc::O_CLOEXEC | libc::O_NOFOLLOW,
                )
            };
            if child < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(unsafe { OwnedFd::from_raw_fd(child) })
        }
    }
    #[cfg(any(target_os = "macos", test))]
    #[derive(Debug, PartialEq, Eq)]
    pub(super) struct MountIdentity {
        fsid: [i32; 2],
        mount_point: Vec<u8>,
    }

    #[cfg(test)]
    pub(super) fn test_mount_identity() {
        let root = MountIdentity {
            fsid: [1, 2],
            mount_point: b"/".to_vec(),
        };
        assert_eq!(
            root,
            MountIdentity {
                fsid: [1, 2],
                mount_point: b"/".to_vec()
            }
        );
        assert_ne!(
            root,
            MountIdentity {
                fsid: [1, 2],
                mount_point: b"/other".to_vec()
            }
        );
        assert_ne!(
            root,
            MountIdentity {
                fsid: [1, 3],
                mount_point: b"/".to_vec()
            }
        );
    }

    #[cfg(target_os = "macos")]
    fn mount_identity(fd: libc::c_int) -> io::Result<MountIdentity> {
        let mut s: libc::statfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstatfs(fd, &mut s) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // Darwin's fsid_t consists of two i32s; libc keeps its fields private.
        let fsid = unsafe { std::mem::transmute::<libc::fsid_t, [i32; 2]>(s.f_fsid) };
        let end = s
            .f_mntonname
            .iter()
            .position(|&c| c == 0)
            .ok_or_else(|| io::Error::other("unterminated mount point"))?;
        let mount_point = s.f_mntonname[..end]
            .iter()
            .map(|&c| c as u8)
            .collect::<Vec<_>>();
        if mount_point.is_empty() {
            return Err(io::Error::other("empty mount point"));
        }
        Ok(MountIdentity { fsid, mount_point })
    }
    fn errno_clear() {
        #[cfg(target_os = "linux")]
        unsafe {
            *libc::__errno_location() = 0;
        }
        #[cfg(target_os = "macos")]
        unsafe {
            *libc::__error() = 0;
        }
    }
    #[cfg(test)]
    thread_local! { static DENY: std::cell::RefCell<(Vec<Vec<u8>>, i32)> = const { std::cell::RefCell::new((Vec::new(), libc::EXDEV)) }; }
    #[cfg(test)]
    pub(super) fn deny(names: &[&[u8]], errno: i32) {
        DENY.with(|d| *d.borrow_mut() = (names.iter().map(|n| n.to_vec()).collect(), errno));
    }
    fn category(name: &[u8]) -> Option<Category> {
        match name {
            b"threads" => Some(Category::Threads),
            b"blobs" | b"assets" => Some(Category::Assets),
            b"logs" => Some(Category::Logs),
            b"tmp" | b"temp" | b"antigravity-tmp" => Some(Category::Temp),
            b"mcp-keys" => Some(Category::Keys),
            b"worktrees" | b"trash" => Some(Category::Worktrees),
            b"cache" | b"caches" => Some(Category::Caches),
            b"speech" => Some(Category::VoiceModels),
            b"models" => Some(Category::Models),
            b"cards.sqlite" | b"cards.sqlite-wal" | b"cards.sqlite-shm" | b"search.sqlite"
            | b"search.sqlite-wal" | b"search.sqlite-shm" => Some(Category::Index),
            _ => None,
        }
    }
    fn valid_thread_id(name: &[u8]) -> bool {
        !name.is_empty()
            && name.len() <= 128
            && name[0] != b'.'
            && name
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    }
    pub fn scan(root: &File, limits: ScanLimits) -> Measurement {
        let mut report = Measurement::new(ScanStatus::Complete);
        let Ok(s) = stat(root.as_raw_fd()) else {
            report.status = ScanStatus::Partial;
            return report;
        };
        if s.st_mode & libc::S_IFMT != libc::S_IFDIR {
            report.status = ScanStatus::Partial;
            return report;
        }
        #[cfg(target_os = "macos")]
        let mount = match mount_identity(root.as_raw_fd()) {
            Ok(mount) => mount,
            Err(_) => {
                report.status = ScanStatus::Partial;
                return report;
            }
        };
        let Ok(dir) = open_confined(root.as_raw_fd(), c".", libc::O_RDONLY | libc::O_DIRECTORY)
        else {
            report.status = ScanStatus::Partial;
            return report;
        };
        #[cfg(target_os = "macos")]
        if mount_identity(dir.as_raw_fd()).ok().as_ref() != Some(&mount) {
            report.status = ScanStatus::Partial;
            return report;
        }
        let boundary = Boundary {
            device: s.st_dev,
            #[cfg(target_os = "macos")]
            mount,
        };
        walk(dir, 0, None, None, &boundary, &limits, &mut report);
        report
    }
    struct Boundary {
        device: libc::dev_t,
        #[cfg(target_os = "macos")]
        mount: MountIdentity,
    }
    fn walk(
        dir: OwnedFd,
        depth: usize,
        category_in: Option<Category>,
        thread: Option<OsString>,
        boundary: &Boundary,
        limits: &ScanLimits,
        out: &mut Measurement,
    ) {
        use std::os::fd::IntoRawFd;
        let raw = dir.into_raw_fd();
        let ptr = unsafe { libc::fdopendir(raw) };
        if ptr.is_null() {
            unsafe {
                libc::close(raw);
            }
            out.status = ScanStatus::Partial;
            return;
        }
        let stream = Stream(ptr);
        loop {
            if out.visited_entries >= limits.max_entries || Instant::now() >= limits.deadline {
                out.status = ScanStatus::Partial;
                break;
            }
            errno_clear();
            let entry = unsafe { libc::readdir(stream.0) };
            if entry.is_null() {
                if io::Error::last_os_error().raw_os_error().unwrap_or(0) != 0 {
                    out.status = ScanStatus::Partial;
                }
                break;
            }
            let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
            let bytes = name.to_bytes();
            if bytes == b"." || bytes == b".." {
                continue;
            }
            out.visited_entries += 1;
            let cat = if depth == 0 {
                category(bytes)
            } else {
                category_in
            };
            let Some(mut cat) = cat else {
                continue;
            };
            if depth == 1
                && ((cat == Category::VoiceModels && bytes != b"models")
                    || (cat == Category::Models && bytes != b"bekko-embedding-v1-a8m"))
            {
                continue;
            }
            let fd = unsafe { libc::dirfd(stream.0) };
            #[cfg(target_os = "linux")]
            let entry_fd = match open_confined(fd, name, libc::O_PATH) {
                Ok(entry) => entry,
                Err(_) => {
                    out.status = ScanStatus::Partial;
                    continue;
                }
            };
            #[cfg(target_os = "linux")]
            let s = match stat(entry_fd.as_raw_fd()) {
                Ok(s) => s,
                Err(_) => {
                    out.status = ScanStatus::Partial;
                    continue;
                }
            };
            // XNU mount_common rejects non-directory mount points (ENOTDIR),
            // so nofollow metadata is sufficient for regular files. Never open
            // an unknown entry: it could be replaced by a device or FIFO.
            #[cfg(target_os = "macos")]
            let s = {
                #[cfg(test)]
                if DENY.with(|d| d.borrow().0.iter().any(|n| n == bytes)) {
                    out.status = ScanStatus::Partial;
                    continue;
                }
                let mut s: libc::stat = unsafe { std::mem::zeroed() };
                if unsafe { libc::fstatat(fd, name.as_ptr(), &mut s, libc::AT_SYMLINK_NOFOLLOW) }
                    != 0
                {
                    out.status = ScanStatus::Partial;
                    continue;
                }
                s
            };
            if s.st_mode & libc::S_IFMT == libc::S_IFLNK {
                continue;
            }
            if s.st_dev != boundary.device {
                out.status = ScanStatus::Partial;
                continue;
            }
            let is_dir = s.st_mode & libc::S_IFMT == libc::S_IFDIR;
            if (depth == 0 || depth == 1)
                && matches!(cat, Category::VoiceModels | Category::Models)
                && !is_dir
            {
                continue;
            }
            let child_thread = if depth == 1 && cat == Category::Threads {
                if bytes.starts_with(b".trash-")
                    || bytes.starts_with(b".restore-staging-")
                    || bytes.starts_with(b".restore-intent-")
                {
                    cat = Category::Recovery;
                }
                if cat == Category::Threads && is_dir && valid_thread_id(bytes) {
                    Some(OsStr::from_bytes(bytes).to_owned())
                } else {
                    None
                }
            } else {
                thread.clone()
            };
            if depth == 2 && cat == Category::Threads && bytes == b"blobs" && child_thread.is_some()
            {
                cat = Category::Assets;
            }
            match s.st_mode & libc::S_IFMT {
                libc::S_IFREG => {
                    let size = s.st_size.max(0) as u64;
                    let value = out.categories.entry(cat).or_default();
                    *value = value.saturating_add(size);
                    if let Some(id) = child_thread {
                        let value = out.threads.entry(id).or_default();
                        *value = value.saturating_add(size);
                    }
                }
                libc::S_IFDIR => {
                    if depth >= limits.max_depth.min(32) {
                        out.status = ScanStatus::Partial;
                        continue;
                    }
                    match open_confined(fd, name, libc::O_RDONLY | libc::O_DIRECTORY) {
                        Ok(child) => match stat(child.as_raw_fd()) {
                            Ok(opened)
                                if opened.st_dev == boundary.device
                                    && opened.st_ino == s.st_ino
                                    && {
                                        #[cfg(target_os = "macos")]
                                        {
                                            mount_identity(child.as_raw_fd()).ok().as_ref()
                                                == Some(&boundary.mount)
                                        }
                                        #[cfg(target_os = "linux")]
                                        {
                                            true
                                        }
                                    } =>
                            {
                                if depth == 1
                                    && cat == Category::Threads
                                    && let Some(id) = &child_thread
                                {
                                    out.threads.entry(id.clone()).or_default();
                                }
                                walk(
                                    child,
                                    depth + 1,
                                    Some(cat),
                                    child_thread,
                                    boundary,
                                    limits,
                                    out,
                                )
                            }
                            _ => out.status = ScanStatus::Partial,
                        },
                        Err(_) => out.status = ScanStatus::Partial,
                    }
                }
                _ => {}
            }
        }
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink, time::Duration};

    #[test]
    fn mount_identity_requires_both_fields() {
        unix::test_mount_identity();
    }

    fn limits(entries: usize) -> ScanLimits {
        ScanLimits {
            max_entries: entries,
            max_depth: 16,
            deadline: std::time::Instant::now() + Duration::from_secs(30),
        }
    }
    fn put(root: &std::path::Path, path: &str, size: usize) {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![0; size]).unwrap();
    }
    #[test]
    fn known_model_cache_and_thread_roots() {
        let dir = tempfile::tempdir().unwrap();
        for (path, size) in [
            ("cache/a", 2),
            ("caches/b", 3),
            ("speech/models/a", 5),
            ("models/bekko-embedding-v1-a8m/rev/a", 7),
            ("speech/settings.json", 100),
            ("models/unknown/a", 100),
            ("threads/.trash-old/log", 11),
            ("threads/.restore-staging-x/blobs/a", 13),
            ("threads/.restore-intent-x", 17),
            ("threads/stray", 19),
            ("threads/.unknown/file", 23),
            ("threads/live/blobs/nested/a", 29),
        ] {
            put(dir.path(), path, size);
        }
        fs::create_dir_all(dir.path().join("threads/empty-valid")).unwrap();
        fs::create_dir_all(dir.path().join("threads/.empty-unknown")).unwrap();
        fs::create_dir_all(dir.path().join("threads/invalid name")).unwrap();
        let names = || {
            let mut names: Vec<_> = fs::read_dir(dir.path().join("threads"))
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect();
            names.sort();
            names
        };
        let before = names();
        let root = fs::File::open(dir.path()).unwrap();
        let first = scan(&root, limits(100));
        let second = scan(&root, limits(100));
        assert_eq!(first.status, ScanStatus::Complete);
        assert_eq!(first.total_bytes(), 129);
        assert_eq!(first.categories[&Category::Caches], 5);
        assert_eq!(first.categories[&Category::VoiceModels], 5);
        assert_eq!(first.categories[&Category::Models], 7);
        assert_eq!(first.categories[&Category::Recovery], 41);
        assert_eq!(first.categories[&Category::Threads], 42);
        assert_eq!(first.categories[&Category::Assets], 29);
        assert_eq!(Category::VoiceModels.as_str(), "voice_models");
        assert_eq!(first.threads.len(), 2);
        assert_eq!(first.threads[std::ffi::OsStr::new("empty-valid")], 0);
        assert_eq!(first.threads[std::ffi::OsStr::new("live")], 29);
        assert_eq!(first.categories, second.categories);
        assert_eq!(first.threads, second.threads);
        assert_eq!(before, names());
        assert_eq!(first.recoverable_bytes, None);
    }
    #[test]
    fn denied_mount_boundaries_are_partial_for_files_and_directories() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "logs/mounted-dir/hidden", 10);
        put(dir.path(), "logs/mounted-file", 20);
        put(dir.path(), "logs/ordinary", 3);
        unix::deny(&[b"mounted-dir", b"mounted-file"], libc::EXDEV);
        let report = scan(&fs::File::open(dir.path()).unwrap(), limits(100));
        unix::deny(&[], libc::EXDEV);
        assert_eq!(report.status, ScanStatus::Partial);
        assert_eq!(report.total_bytes(), 3);
    }
    #[test]
    fn root_entries_and_unavailable_kernel_guard_are_partial() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "logs/hidden", 10);
        put(dir.path(), "cards.sqlite", 20);
        let root = fs::File::open(dir.path()).unwrap();
        for errno in [libc::EXDEV, libc::ENOSYS, libc::EPERM] {
            unix::deny(&[b"logs", b"cards.sqlite"], errno);
            let report = scan(&root, limits(100));
            unix::deny(&[], libc::EXDEV);
            assert_eq!(report.status, ScanStatus::Partial);
            assert_eq!(report.total_bytes(), 0);
        }
        for errno in [libc::ENOSYS, libc::EPERM] {
            unix::deny(&[b"."], errno);
            let report = scan(&root, limits(100));
            unix::deny(&[], libc::EXDEV);
            assert_eq!(report.status, ScanStatus::Partial);
            assert_eq!(report.visited_entries, 0);
        }
    }
    #[test]
    fn exact_totals_and_thread_blobs() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "threads/a/log", 3);
        put(dir.path(), "threads/a/blobs/one", 5);
        put(dir.path(), "blobs/two", 7);
        put(dir.path(), "logs/host", 11);
        put(dir.path(), "unowned/file", 100);
        let report = scan(&fs::File::open(dir.path()).unwrap(), limits(100));
        assert_eq!(report.status, ScanStatus::Complete);
        assert_eq!(report.categories[&Category::Threads], 3);
        assert_eq!(report.categories[&Category::Assets], 12);
        assert_eq!(report.categories[&Category::Logs], 11);
        assert_eq!(report.threads[std::ffi::OsStr::new("a")], 8);
        assert_eq!(report.total_bytes(), 26);
        assert_eq!(report.recoverable_bytes, None);
    }
    #[test]
    fn skips_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "logs/real", 4);
        symlink(dir.path().join("logs"), dir.path().join("blobs")).unwrap();
        symlink(dir.path().join("logs/real"), dir.path().join("logs/link")).unwrap();
        let report = scan(&fs::File::open(dir.path()).unwrap(), limits(100));
        assert_eq!(report.status, ScanStatus::Complete);
        assert_eq!(report.total_bytes(), 4);
    }
    #[test]
    fn budget_is_shared_and_partial() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..50 {
            put(dir.path(), &format!("threads/{i}/log"), 1);
        }
        let report = scan(&fs::File::open(dir.path()).unwrap(), limits(8));
        assert_eq!(report.status, ScanStatus::Partial);
        assert!(report.visited_entries <= 8);
    }
    #[test]
    fn deadline_and_depth_limits_are_partial() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "threads/a/blobs/file", 3);
        let root = fs::File::open(dir.path()).unwrap();
        let mut bounded = limits(100);
        bounded.max_depth = 1;
        assert_eq!(scan(&root, bounded).status, ScanStatus::Partial);
        bounded.deadline = std::time::Instant::now();
        let report = scan(&root, bounded);
        assert_eq!(report.status, ScanStatus::Partial);
        assert_eq!(report.visited_entries, 0);
    }
    #[test]
    fn invalid_root_is_partial() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "file", 1);
        let root = fs::File::open(dir.path().join("file")).unwrap();
        assert_eq!(scan(&root, limits(100)).status, ScanStatus::Partial);
    }
    #[test]
    fn many_threads_are_attributed() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..200 {
            put(dir.path(), &format!("threads/{i}/blobs/file"), 2);
        }
        let report = scan(&fs::File::open(dir.path()).unwrap(), limits(2000));
        assert_eq!(report.status, ScanStatus::Complete);
        assert_eq!(report.threads.len(), 200);
        assert_eq!(report.total_bytes(), 400);
    }
}
