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

/// Identity from an ownership-verified directory, when available.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DirectoryIdentity {
    pub device: u64,
    pub inode: u64,
}

/// Report-only discoveries. Neither a name nor this report authorizes removal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildOutputKind {
    NodeModules,
    CargoTarget,
}

#[derive(Debug, PartialEq, Eq)]
pub struct BuildOutput {
    pub relative_path: std::path::PathBuf,
    pub kind: BuildOutputKind,
    pub logical_bytes: Option<u64>,
}

#[derive(Debug)]
pub struct BuildOutputScan {
    pub status: ScanStatus,
    pub outputs: Vec<BuildOutput>,
    pub visited_entries: usize,
}

/// Discover names below one receipt-verified worktree; `root` is the open data directory.
/// `components` are the individual components after `worktrees`, and `expected` is
/// the caller's verified worktree identity. Results are observations only.
pub fn discover_build_outputs(
    root: &File,
    components: &[&std::ffi::OsStr],
    expected: DirectoryIdentity,
    limits: ScanLimits,
    max_outputs: usize,
) -> std::io::Result<BuildOutputScan> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        unix::build_outputs::discover(root, components, expected, limits, max_outputs)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (root, components, expected, limits, max_outputs);
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "confined scan unsupported",
        ))
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct CandidateMeasurement {
    pub logical_bytes: u64,
    pub stamp: [u8; 32],
    pub identity: DirectoryIdentity,
}

/// Measure one candidate below `worktrees`, using only single relative components.
/// An error means the result must not be used for authorization.
/// On macOS access is checked by name between metadata observations, which cannot
/// exclude replacement and restoration during the check. The stamp is an observation;
/// deletion additionally requires Part 5 snapshot capture and verification.
pub fn measure_candidate(
    root: &File,
    components: &[&std::ffi::OsStr],
    expected: Option<DirectoryIdentity>,
    limits: ScanLimits,
) -> std::io::Result<CandidateMeasurement> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        unix::measure_candidate(root, components, expected, limits)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (root, components, expected, limits);
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "confined scan unsupported",
        ))
    }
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
    pub(super) mod build_outputs;
    use super::*;
    use sha2::{Digest, Sha256};
    use std::{
        ffi::{CStr, OsStr},
        io,
        os::{
            fd::{AsRawFd, FromRawFd, OwnedFd},
            unix::ffi::OsStrExt,
        },
    };

    #[cfg(test)]
    thread_local! { static ACCESS_ERROR: std::cell::Cell<Option<i32>> = const { std::cell::Cell::new(None) }; }

    #[cfg(test)]
    pub(super) fn deny_file_access(errno: Option<i32>) {
        ACCESS_ERROR.with(|value| value.set(errno));
    }

    #[cfg(target_os = "macos")]
    fn verify_file_read_access(parent: libc::c_int, name: &CStr) -> io::Result<()> {
        #[cfg(test)]
        if let Some(errno) = ACCESS_ERROR.with(|value| value.get()) {
            return Err(io::Error::from_raw_os_error(errno));
        }
        // Single-component, parent-relative lookup; do not follow a substituted symlink.
        let result = unsafe {
            libc::faccessat(
                parent,
                name.as_ptr(),
                libc::R_OK,
                libc::AT_EACCESS | libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if result != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    fn verify_file_read_access(fd: libc::c_int) -> io::Result<()> {
        #[cfg(test)]
        if let Some(errno) = ACCESS_ERROR.with(|value| value.get()) {
            return Err(io::Error::from_raw_os_error(errno));
        }
        // An empty path names the pinned O_PATH descriptor, including if the name
        // is replaced. No path-based fallback is safe on older kernels.
        let result = unsafe {
            libc::syscall(
                libc::SYS_faccessat2,
                fd,
                c"".as_ptr(),
                libc::R_OK,
                libc::AT_EMPTY_PATH | libc::AT_EACCESS,
            )
        };
        if result != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    fn invalid() -> io::Error {
        io::Error::other("candidate scan incomplete or changed")
    }
    fn identity(s: &libc::stat) -> DirectoryIdentity {
        #[cfg(target_os = "macos")]
        let device = s.st_dev as u64;
        #[cfg(target_os = "linux")]
        let device = s.st_dev;
        #[cfg(target_pointer_width = "64")]
        let inode = s.st_ino;
        #[cfg(target_pointer_width = "32")]
        let inode = u64::from(s.st_ino);
        DirectoryIdentity { device, inode }
    }
    fn metadata(s: &libc::stat) -> Vec<u8> {
        let mut v = Vec::new();
        let id = identity(s);
        for n in [
            id.device,
            id.inode,
            s.st_mode as u64,
            s.st_size as u64,
            s.st_mtime as u64,
            s.st_mtime_nsec as u64,
            s.st_ctime as u64,
            s.st_ctime_nsec as u64,
        ] {
            v.extend_from_slice(&n.to_be_bytes());
        }
        v
    }
    fn stat_at(fd: libc::c_int, name: &CStr) -> io::Result<libc::stat> {
        let mut s = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstatat(fd, name.as_ptr(), &mut s, libc::AT_SYMLINK_NOFOLLOW) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(s)
    }
    fn field(hash: &mut Sha256, bytes: &[u8]) {
        hash.update((bytes.len() as u64).to_be_bytes());
        hash.update(bytes);
    }
    pub(super) fn measure_candidate(
        root: &File,
        components: &[&OsStr],
        expected: Option<DirectoryIdentity>,
        limits: ScanLimits,
    ) -> io::Result<CandidateMeasurement> {
        use std::ffi::CString;
        if components.is_empty() || components.len() > 32 {
            return Err(invalid());
        }
        let root_stat = stat(root.as_raw_fd())?;
        if root_stat.st_mode & libc::S_IFMT != libc::S_IFDIR {
            return Err(invalid());
        }
        #[cfg(target_os = "macos")]
        let mount = mount_identity(root.as_raw_fd())?;
        let boundary = Boundary {
            device: root_stat.st_dev,
            #[cfg(target_os = "macos")]
            mount,
        };
        let mut parent = open_confined(root.as_raw_fd(), c".", libc::O_RDONLY | libc::O_DIRECTORY)?;
        let mut ancestors = Vec::new();
        for name in std::iter::once(OsStr::new("worktrees")).chain(components.iter().copied()) {
            let bytes = name.as_bytes();
            if bytes.is_empty() || bytes == b"." || bytes == b".." || bytes.contains(&b'/') {
                return Err(invalid());
            }
            if Instant::now() >= limits.deadline {
                return Err(invalid());
            }
            let name = CString::new(bytes).map_err(|_| invalid())?;
            let before = stat_at(parent.as_raw_fd(), &name)?;
            let child = open_confined(
                parent.as_raw_fd(),
                &name,
                libc::O_RDONLY | libc::O_DIRECTORY,
            )?;
            let opened = stat(child.as_raw_fd())?;
            if metadata(&before) != metadata(&opened)
                || !within(&opened, child.as_raw_fd(), &boundary)
            {
                return Err(invalid());
            }
            ancestors.push((parent, name, metadata(&opened)));
            parent = child;
        }
        let selected = stat(parent.as_raw_fd())?;
        let id = identity(&selected);
        if expected.is_some_and(|v| v != id) {
            return Err(invalid());
        }
        let mut hash = Sha256::new();
        field(&mut hash, b"goat2-candidate-metadata-v1");
        field(&mut hash, &root_stat.st_dev.to_be_bytes());
        field(&mut hash, &root_stat.st_ino.to_be_bytes());
        let mut count = 0;
        let mut total = 0u64;
        candidate_walk(
            parent, 0, &boundary, &limits, &mut count, &mut total, &mut hash,
        )?;
        for (parent, name, before) in ancestors.iter().rev() {
            if metadata(&stat_at(parent.as_raw_fd(), name)?) != *before {
                return Err(invalid());
            }
        }
        if Instant::now() >= limits.deadline {
            return Err(invalid());
        }
        Ok(CandidateMeasurement {
            logical_bytes: total,
            stamp: hash.finalize().into(),
            identity: id,
        })
    }
    fn within(s: &libc::stat, fd: libc::c_int, boundary: &Boundary) -> bool {
        s.st_dev == boundary.device && {
            #[cfg(target_os = "macos")]
            {
                mount_identity(fd).ok().as_ref() == Some(&boundary.mount)
            }
            #[cfg(target_os = "linux")]
            {
                let _ = fd;
                true
            }
        }
    }
    fn candidate_walk(
        dir: OwnedFd,
        depth: usize,
        boundary: &Boundary,
        limits: &ScanLimits,
        count: &mut usize,
        total: &mut u64,
        hash: &mut Sha256,
    ) -> io::Result<()> {
        use std::{ffi::CString, os::fd::IntoRawFd};
        if Instant::now() >= limits.deadline {
            return Err(invalid());
        }
        let before = stat(dir.as_raw_fd())?;
        field(hash, &metadata(&before));
        let raw = dir.into_raw_fd();
        let ptr = unsafe { libc::fdopendir(raw) };
        if ptr.is_null() {
            unsafe {
                libc::close(raw);
            }
            return Err(io::Error::last_os_error());
        }
        let stream = Stream(ptr);
        let fd = unsafe { libc::dirfd(stream.0) };
        let mut names = Vec::new();
        loop {
            if Instant::now() >= limits.deadline {
                return Err(invalid());
            }
            errno_clear();
            let ent = unsafe { libc::readdir(stream.0) };
            if ent.is_null() {
                if io::Error::last_os_error().raw_os_error().unwrap_or(0) != 0 {
                    return Err(io::Error::last_os_error());
                }
                break;
            }
            let name = unsafe { CStr::from_ptr((*ent).d_name.as_ptr()) };
            if name.to_bytes() == b"." || name.to_bytes() == b".." {
                continue;
            }
            if *count >= limits.max_entries {
                return Err(invalid());
            }
            *count += 1;
            names.push(CString::new(name.to_bytes()).map_err(|_| invalid())?);
        }
        names.sort_by(|a, b| a.to_bytes().cmp(b.to_bytes()));
        for name in names {
            if Instant::now() >= limits.deadline {
                return Err(invalid());
            }
            let s = stat_at(fd, &name)?;
            if s.st_dev != boundary.device || s.st_size < 0 {
                return Err(invalid());
            }
            field(hash, b"entry");
            field(hash, name.to_bytes());
            field(hash, &metadata(&s));
            match s.st_mode & libc::S_IFMT {
                libc::S_IFDIR => {
                    if depth >= limits.max_depth.min(32) {
                        return Err(invalid());
                    }
                    let child = open_confined(fd, &name, libc::O_RDONLY | libc::O_DIRECTORY)?;
                    let opened = stat(child.as_raw_fd())?;
                    if metadata(&s) != metadata(&opened)
                        || !within(&opened, child.as_raw_fd(), boundary)
                    {
                        return Err(invalid());
                    }
                    candidate_walk(child, depth + 1, boundary, limits, count, total, hash)?;
                }
                libc::S_IFREG => {
                    #[cfg(target_os = "linux")]
                    {
                        let child = open_confined(fd, &name, libc::O_PATH)?;
                        if metadata(&stat(child.as_raw_fd())?) != metadata(&s) {
                            return Err(invalid());
                        }
                        verify_file_read_access(child.as_raw_fd())?;
                        if metadata(&stat(child.as_raw_fd())?) != metadata(&s) {
                            return Err(invalid());
                        }
                        *total = total.checked_add(s.st_size as u64).ok_or_else(invalid)?;
                    }
                    #[cfg(target_os = "macos")]
                    {
                        verify_file_read_access(fd, &name)?;
                        if metadata(&stat_at(fd, &name)?) != metadata(&s) {
                            return Err(invalid());
                        }
                        *total = total.checked_add(s.st_size as u64).ok_or_else(invalid)?;
                    }
                }
                libc::S_IFLNK => {
                    #[cfg(target_os = "linux")]
                    {
                        let child = open_confined(fd, &name, libc::O_PATH)?;
                        if metadata(&stat(child.as_raw_fd())?) != metadata(&s) {
                            return Err(invalid());
                        }
                    }
                }
                _ => return Err(invalid()),
            }
            if metadata(&stat_at(fd, &name)?) != metadata(&s) {
                return Err(invalid());
            }
        }
        if metadata(&stat(fd)?) != metadata(&before) {
            return Err(invalid());
        }
        field(hash, b"end-directory");
        Ok(())
    }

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
            b"tmp" | b"temp" => Some(Category::Temp),
            b"mcp-keys" => Some(Category::Keys),
            b"worktrees" => Some(Category::Worktrees),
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
    fn candidate_rejects_denied_and_unsupported_file_access_checks() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "worktrees/project/candidate/file", 3);
        let root = fs::File::open(fs::canonicalize(dir.path()).unwrap()).unwrap();
        let parts = [
            std::ffi::OsStr::new("project"),
            std::ffi::OsStr::new("candidate"),
        ];
        for errno in [libc::EACCES, libc::ENOSYS] {
            unix::deny_file_access(Some(errno));
            let result = measure_candidate(&root, &parts, None, limits(100));
            unix::deny_file_access(None);
            assert_eq!(result.unwrap_err().raw_os_error(), Some(errno));
        }
    }

    #[test]
    fn candidate_measurement_is_stable_and_bounded() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "worktrees/project/one/nested/file", 3);
        put(dir.path(), "worktrees/project/two/file", 100);
        let root = fs::File::open(fs::canonicalize(dir.path()).unwrap()).unwrap();
        let parts = [std::ffi::OsStr::new("project"), std::ffi::OsStr::new("one")];
        let first = measure_candidate(&root, &parts, None, limits(100)).unwrap();
        assert_eq!(first.logical_bytes, 3);
        assert_eq!(
            first,
            measure_candidate(&root, &parts, None, limits(100)).unwrap()
        );
        fs::rename(
            dir.path().join("worktrees/project/one/nested/file"),
            dir.path().join("worktrees/project/one/nested/other"),
        )
        .unwrap();
        let changed = measure_candidate(&root, &parts, None, limits(100)).unwrap();
        assert_eq!(changed.logical_bytes, first.logical_bytes);
        assert_ne!(changed.stamp, first.stamp);
        assert!(measure_candidate(&root, &parts, None, limits(1)).is_err());
        assert!(
            measure_candidate(&root, &[std::ffi::OsStr::new("..")], None, limits(100)).is_err()
        );
        symlink("one", dir.path().join("worktrees/project/link")).unwrap();
        assert!(
            measure_candidate(
                &root,
                &[
                    std::ffi::OsStr::new("project"),
                    std::ffi::OsStr::new("link")
                ],
                None,
                limits(100)
            )
            .is_err()
        );
        symlink("/", dir.path().join("worktrees/project/one/outside")).unwrap();
        let with_link = measure_candidate(&root, &parts, None, limits(100)).unwrap();
        assert_eq!(with_link.logical_bytes, 3);
        assert_ne!(with_link.stamp, changed.stamp);
        assert!(
            measure_candidate(
                &root,
                &parts,
                Some(DirectoryIdentity {
                    device: 0,
                    inode: 0
                }),
                limits(100)
            )
            .is_err()
        );
        let mut expired = limits(100);
        expired.deadline = Instant::now();
        assert!(measure_candidate(&root, &parts, None, expired).is_err());
        let mut shallow = limits(100);
        shallow.max_depth = 0;
        assert!(measure_candidate(&root, &parts, None, shallow).is_err());
        fs::create_dir(dir.path().join("worktrees/project/empty")).unwrap();
        let empty = [
            std::ffi::OsStr::new("project"),
            std::ffi::OsStr::new("empty"),
        ];
        assert_eq!(
            measure_candidate(&root, &empty, None, limits(100))
                .unwrap()
                .logical_bytes,
            0
        );
        unix::deny(&[b"nested"], libc::EXDEV);
        assert!(measure_candidate(&root, &parts, None, limits(100)).is_err());
        unix::deny(&[], libc::EXDEV);
    }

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
