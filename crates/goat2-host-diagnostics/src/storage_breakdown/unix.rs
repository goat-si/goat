//! Unix dirfd-confined disk breakdown scanner and TOCTOU-safe bounded cleanup.
//!
//! Security invariants:
//! - On Linux, child resolution uses `SYS_openat2` with `RESOLVE_NO_SYMLINKS | RESOLVE_NO_XDEV`
//!   and NEVER downgrades to `openat` on `ENOSYS`/`EPERM`/`EXDEV` (destructive cleanup fails
//!   closed; read-only breakdown marks `Partial`).
//! - On macOS, child resolution uses `openat(..., O_NOFOLLOW | O_CLOEXEC)` paired with `fstat`
//!   device/inode checks and `fstatfs` `MountIdentity { fsid, mount_point }` checks.
//! - Non-directory inspection on Linux uses `O_PATH` so FIFOs/devices are never opened.
//! - Destructive cleanup quarantines the leaf via `renameat` inside `parent_fd`, re-validates the
//!   entire quarantined tree via dirfd (including non-blocking `flock(LOCK_EX | LOCK_NB)` on every
//!   regular file and directory), performs non-destructive rollback (`linkat` for files,
//!   `renameat2(RENAME_NOREPLACE)` / `renameatx_np(RENAME_EXCL)` for dirs, `.storage-kept-*`
//!   fallback if `EEXIST`) on any pre-unlink refusal, and unlinks bottom-up via `unlinkat`.

use std::collections::BTreeSet;
use std::ffi::{CStr, CString};
use std::fs;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Instant;

use super::{
    BreakdownStatus, CleanupOutcome, CleanupScope, DiskUsageBreakdown, DiskUsageCategory,
    StorageBreakdownService, ThreadDiskUsage, TraversalLimits, is_root_db_or_wal_name,
    is_valid_thread_id,
};

struct DirStream(*mut libc::DIR);
impl Drop for DirStream {
    fn drop(&mut self) {
        // SAFETY: `self.0` was returned by `fdopendir` and has not been closed yet.
        unsafe {
            libc::closedir(self.0);
        }
    }
}

#[cfg(target_os = "macos")]
#[derive(Debug, Clone, PartialEq, Eq)]
struct MountIdentity {
    fsid: [i32; 2],
    mount_point: Vec<u8>,
}

#[derive(Debug, Clone)]
pub(super) struct MountBoundary {
    pub(super) device: libc::dev_t,
    #[cfg(target_os = "macos")]
    mount: MountIdentity,
}

#[cfg(all(test, target_os = "linux"))]
thread_local! {
    static TEST_DENY_OPENAT2: std::cell::RefCell<Option<(Vec<Vec<u8>>, i32)>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(all(test, target_os = "linux"))]
pub(super) fn set_test_openat2_deny(names: &[&[u8]], errno: i32) {
    TEST_DENY_OPENAT2.with(|cell| {
        *cell.borrow_mut() = if names.is_empty() {
            None
        } else {
            Some((names.iter().map(|n| n.to_vec()).collect(), errno))
        };
    });
}

fn errno_clear() {
    #[cfg(target_os = "linux")]
    // SAFETY: `__errno_location` returns a valid thread-local pointer.
    unsafe {
        *libc::__errno_location() = 0;
    }
    #[cfg(target_os = "macos")]
    // SAFETY: `__error` returns a valid thread-local pointer.
    unsafe {
        *libc::__error() = 0;
    }
}

pub(super) fn fstat_fd(fd: libc::c_int) -> io::Result<libc::stat> {
    // SAFETY: `libc::stat` is plain-old-data and zero-initialization is valid before `fstat`.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: `fd` is open and `st` is a valid out-pointer.
    if unsafe { libc::fstat(fd, &mut st) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(st)
}

#[cfg(target_os = "macos")]
fn mount_identity(fd: libc::c_int) -> io::Result<MountIdentity> {
    // SAFETY: `libc::statfs` is POD; zero-initialization before `fstatfs` is valid.
    let mut s: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: `fd` is open and `s` is a valid out-pointer.
    if unsafe { libc::fstatfs(fd, &mut s) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: Darwin `fsid_t` has the exact layout of `[i32; 2]`.
    let fsid = unsafe { std::mem::transmute::<libc::fsid_t, [i32; 2]>(s.f_fsid) };
    let end = s
        .f_mntonname
        .iter()
        .position(|&c| c == 0)
        .ok_or_else(|| io::Error::other("unterminated mount point"))?;
    let mount_point: Vec<u8> = s.f_mntonname[..end].iter().map(|&c| c as u8).collect();
    if mount_point.is_empty() {
        return Err(io::Error::other("empty mount point"));
    }
    Ok(MountIdentity { fsid, mount_point })
}

/// Opens an existing directory root without following symlinks and verifies its opened `(st_dev, st_ino)`
/// matches `canonicalize(path)` so root swaps between canonicalization and open fail closed.
pub(super) fn open_verified_root(
    path: &Path,
) -> Result<(OwnedFd, MountBoundary, PathBuf), (CleanupOutcome, String)> {
    let meta = fs::symlink_metadata(path).map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            (
                CleanupOutcome::SkippedMissing,
                format!("root not found: {e}"),
            )
        } else {
            (
                CleanupOutcome::RefusedOutsideBoundary,
                format!("cannot inspect root: {e}"),
            )
        }
    })?;
    if meta.file_type().is_symlink() {
        return Err((
            CleanupOutcome::RefusedSymlinkOrReparse,
            "root directory is a symlink".to_owned(),
        ));
    }
    if !meta.is_dir() {
        return Err((
            CleanupOutcome::RefusedOutsideBoundary,
            "root path is not a directory".to_owned(),
        ));
    }
    let canonical = fs::canonicalize(path).map_err(|e| {
        (
            CleanupOutcome::RefusedOutsideBoundary,
            format!("cannot canonicalize root: {e}"),
        )
    })?;
    let canon_meta = fs::symlink_metadata(&canonical).map_err(|e| {
        (
            CleanupOutcome::RefusedOutsideBoundary,
            format!("cannot stat canonical root: {e}"),
        )
    })?;
    let c_path = CString::new(canonical.as_os_str().as_bytes()).map_err(|_| {
        (
            CleanupOutcome::RefusedOutsideBoundary,
            "root path contains NUL".to_owned(),
        )
    })?;
    // SAFETY: `c_path` is NUL-terminated.
    let raw = unsafe {
        libc::open(
            c_path.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if raw < 0 {
        let err = io::Error::last_os_error();
        let outcome = if err.raw_os_error() == Some(libc::ELOOP) {
            CleanupOutcome::RefusedSymlinkOrReparse
        } else {
            CleanupOutcome::RefusedOutsideBoundary
        };
        return Err((outcome, format!("cannot open root no-follow: {err}")));
    }
    // SAFETY: `raw` is a newly opened owned file descriptor.
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    let st = fstat_fd(fd.as_raw_fd()).map_err(|e| {
        (
            CleanupOutcome::RefusedOutsideBoundary,
            format!("fstat root failed: {e}"),
        )
    })?;
    if st.st_mode & libc::S_IFMT != libc::S_IFDIR {
        return Err((
            CleanupOutcome::RefusedOutsideBoundary,
            "opened root is not a directory".to_owned(),
        ));
    }
    if st.st_dev as u64 != canon_meta.dev() || st.st_ino as u64 != canon_meta.ino() {
        return Err((
            CleanupOutcome::RefusedOutsideBoundary,
            "root directory identity changed during open (TOCTOU detected)".to_owned(),
        ));
    }
    #[cfg(target_os = "macos")]
    let mount = mount_identity(fd.as_raw_fd()).map_err(|e| {
        (
            CleanupOutcome::RefusedCrossDeviceOrMount,
            format!("cannot inspect root mount identity: {e}"),
        )
    })?;
    let boundary = MountBoundary {
        device: st.st_dev,
        #[cfg(target_os = "macos")]
        mount,
    };
    Ok((fd, boundary, canonical))
}

/// Resolves a single child entry beneath an opened parent directory fd without following symlinks
/// or crossing mount boundaries. On Linux, uses `SYS_openat2` and NEVER downgrades to `openat`.
pub(super) fn open_confined(
    parent_fd: libc::c_int,
    name: &CStr,
    flags: libc::c_int,
    boundary: &MountBoundary,
) -> io::Result<OwnedFd> {
    #[cfg(all(test, target_os = "linux"))]
    if let Some(errno) = TEST_DENY_OPENAT2.with(|cell| {
        cell.borrow().as_ref().and_then(|(names, errno)| {
            names
                .iter()
                .any(|n| n.as_slice() == b"*" || n.as_slice() == name.to_bytes())
                .then_some(*errno)
        })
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
        // SAFETY: `parent_fd` is valid, `name` is NUL-terminated, `how` matches kernel `struct open_how`.
        let child = unsafe {
            libc::syscall(
                libc::SYS_openat2,
                parent_fd,
                name.as_ptr(),
                &how,
                std::mem::size_of::<OpenHow>(),
            )
        };
        if child < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `child` is a newly opened owned fd.
        let owned = unsafe { OwnedFd::from_raw_fd(child as libc::c_int) };
        let st = fstat_fd(owned.as_raw_fd())?;
        if st.st_dev != boundary.device {
            return Err(io::Error::from_raw_os_error(libc::EXDEV));
        }
        Ok(owned)
    }

    #[cfg(not(target_os = "linux"))]
    {
        // SAFETY: `parent_fd` is valid and `name` is NUL-terminated.
        let child = unsafe {
            libc::openat(
                parent_fd,
                name.as_ptr(),
                flags | libc::O_CLOEXEC | libc::O_NOFOLLOW,
            )
        };
        if child < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `child` is a newly opened owned fd.
        let owned = unsafe { OwnedFd::from_raw_fd(child) };
        let st = fstat_fd(owned.as_raw_fd())?;
        if st.st_dev != boundary.device {
            return Err(io::Error::from_raw_os_error(libc::EXDEV));
        }
        #[cfg(target_os = "macos")]
        if (st.st_mode & libc::S_IFMT) == libc::S_IFDIR
            && mount_identity(owned.as_raw_fd()).ok().as_ref() != Some(&boundary.mount)
        {
            return Err(io::Error::from_raw_os_error(libc::EXDEV));
        }
        Ok(owned)
    }
}

pub(super) fn read_dir_entries(dir_fd: libc::c_int) -> io::Result<Vec<CString>> {
    // SAFETY: duplicating an open fd with CLOEXEC is safe.
    let dup = unsafe { libc::fcntl(dir_fd, libc::F_DUPFD_CLOEXEC, 0) };
    if dup < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `dup` is an owned directory fd; `fdopendir` takes ownership on success.
    let ptr = unsafe { libc::fdopendir(dup) };
    if ptr.is_null() {
        let err = io::Error::last_os_error();
        // SAFETY: `fdopendir` failed so we still own `dup`.
        unsafe {
            libc::close(dup);
        }
        return Err(err);
    }
    let stream = DirStream(ptr);
    let mut entries = Vec::new();
    loop {
        errno_clear();
        // SAFETY: `stream.0` is a valid open `DIR*`.
        let ent = unsafe { libc::readdir(stream.0) };
        if ent.is_null() {
            let err = io::Error::last_os_error();
            if err.raw_os_error().unwrap_or(0) != 0 {
                return Err(err);
            }
            break;
        }
        // SAFETY: `d_name` is a NUL-terminated entry name valid until the next `readdir`.
        let cname = unsafe { CStr::from_ptr((*ent).d_name.as_ptr()) };
        let bytes = cname.to_bytes();
        if bytes == b"." || bytes == b".." {
            continue;
        }
        entries.push(cname.to_owned());
    }
    Ok(entries)
}

pub(super) fn stat_child_confined(
    parent_fd: libc::c_int,
    name: &CStr,
    boundary: &MountBoundary,
) -> io::Result<libc::stat> {
    #[cfg(target_os = "linux")]
    {
        let entry_fd = open_confined(parent_fd, name, libc::O_PATH, boundary)?;
        fstat_fd(entry_fd.as_raw_fd())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstatat(parent_fd, name.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) }
            != 0
        {
            return Err(io::Error::last_os_error());
        }
        if (st.st_mode & libc::S_IFMT) != libc::S_IFLNK && st.st_dev != boundary.device {
            return Err(io::Error::from_raw_os_error(libc::EXDEV));
        }
        Ok(st)
    }
}

pub(super) fn scan_breakdown(
    service: &StorageBreakdownService,
    limits: TraversalLimits,
    normalized_active: &BTreeSet<String>,
) -> DiskUsageBreakdown {
    let mut report = DiskUsageBreakdown::empty(
        &service.data_dir,
        service.cache_root.as_deref(),
        BreakdownStatus::Complete,
    );
    let deadline = Instant::now() + limits.max_duration;
    let mut scanned_scratch_roots: Vec<PathBuf> = Vec::new();

    if let Ok((root_fd, boundary, canon_data)) = open_verified_root(&service.data_dir) {
        if let Ok(entries) = read_dir_entries(root_fd.as_raw_fd()) {
            for cname in entries {
                if report.visited_entries >= limits.max_entries || Instant::now() >= deadline {
                    report.status = BreakdownStatus::Partial;
                    break;
                }
                report.visited_entries += 1;
                let name_str = cname.to_string_lossy();
                let category = match name_str.as_ref() {
                    "threads" => Some(DiskUsageCategory::ThreadDbsWal),
                    "blobs" | "assets" => Some(DiskUsageCategory::AttachmentsBlobs),
                    "worktrees" | "trash" => Some(DiskUsageCategory::ManagedWorktrees),
                    "tmp" | "temp" | "cache" | "caches" | "scratch" | "antigravity-tmp" => {
                        Some(DiskUsageCategory::ScratchCaches)
                    }
                    other if is_root_db_or_wal_name(other) => Some(DiskUsageCategory::ThreadDbsWal),
                    _ => None,
                };
                let Some(cat) = category else {
                    continue;
                };
                let st = match stat_child_confined(root_fd.as_raw_fd(), &cname, &boundary) {
                    Ok(st) => st,
                    Err(e) => {
                        record_stat_error(&mut report, cat, &e);
                        continue;
                    }
                };
                match st.st_mode & libc::S_IFMT {
                    libc::S_IFLNK => {
                        if let Some(entry) = report.categories.get_mut(&cat) {
                            entry.skipped_symlinks += 1;
                        }
                    }
                    libc::S_IFREG => {
                        let size = st.st_size.max(0) as u64;
                        if let Some(entry) = report.categories.get_mut(&cat) {
                            entry.bytes = entry.bytes.saturating_add(size);
                            entry.file_count += 1;
                        }
                    }
                    libc::S_IFDIR => {
                        if cat == DiskUsageCategory::ScratchCaches {
                            scanned_scratch_roots.push(canon_data.join(name_str.as_ref()));
                        }
                        if limits.max_depth == 0 {
                            mark_truncated(&mut report, cat);
                            continue;
                        }
                        match open_confined(
                            root_fd.as_raw_fd(),
                            &cname,
                            libc::O_RDONLY | libc::O_DIRECTORY,
                            &boundary,
                        ) {
                            Ok(child_fd) => {
                                if let Some(entry) = report.categories.get_mut(&cat) {
                                    entry.dir_count += 1;
                                }
                                let is_threads_root = name_str == "threads";
                                let ctx = WalkCtx {
                                    boundary: &boundary,
                                    limits: &limits,
                                    deadline,
                                    normalized_active,
                                };
                                walk_breakdown_dir(
                                    child_fd,
                                    1,
                                    cat,
                                    is_threads_root,
                                    None,
                                    &ctx,
                                    &mut report,
                                );
                            }
                            Err(e) => record_stat_error(&mut report, cat, &e),
                        }
                    }
                    _ => {}
                }
            }
        } else {
            report.status = BreakdownStatus::Partial;
        }
    } else if service.data_dir.exists() {
        report.status = BreakdownStatus::Partial;
    }

    if let Some(cache_root) = &service.cache_root {
        match open_verified_root(cache_root) {
            Ok((cache_fd, cache_boundary, canon_cache)) => {
                for sub in CleanupScope::ManagedCacheRoot.allowed_subroots() {
                    if report.visited_entries >= limits.max_entries || Instant::now() >= deadline {
                        mark_truncated(&mut report, DiskUsageCategory::ScratchCaches);
                        break;
                    }
                    let sub_path = canon_cache.join(sub);
                    let canon_sub = fs::canonicalize(&sub_path).unwrap_or(sub_path);
                    if scanned_scratch_roots
                        .iter()
                        .any(|seen| canon_sub.starts_with(seen) || seen.starts_with(&canon_sub))
                    {
                        continue;
                    }
                    let Ok(cname) = CString::new(*sub) else {
                        continue;
                    };
                    match stat_child_confined(cache_fd.as_raw_fd(), &cname, &cache_boundary) {
                        Ok(st) if (st.st_mode & libc::S_IFMT) == libc::S_IFLNK => {
                            if let Some(entry) =
                                report.categories.get_mut(&DiskUsageCategory::ScratchCaches)
                            {
                                entry.skipped_symlinks += 1;
                            }
                        }
                        Ok(st) if (st.st_mode & libc::S_IFMT) == libc::S_IFDIR => {
                            match open_confined(
                                cache_fd.as_raw_fd(),
                                &cname,
                                libc::O_RDONLY | libc::O_DIRECTORY,
                                &cache_boundary,
                            ) {
                                Ok(sub_fd) => {
                                    scanned_scratch_roots.push(canon_sub);
                                    if let Some(entry) =
                                        report.categories.get_mut(&DiskUsageCategory::ScratchCaches)
                                    {
                                        entry.dir_count += 1;
                                    }
                                    let ctx = WalkCtx {
                                        boundary: &cache_boundary,
                                        limits: &limits,
                                        deadline,
                                        normalized_active,
                                    };
                                    walk_breakdown_dir(
                                        sub_fd,
                                        1,
                                        DiskUsageCategory::ScratchCaches,
                                        false,
                                        None,
                                        &ctx,
                                        &mut report,
                                    );
                                }
                                Err(e) => record_stat_error(
                                    &mut report,
                                    DiskUsageCategory::ScratchCaches,
                                    &e,
                                ),
                            }
                        }
                        Ok(_) => {}
                        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                        Err(e) => {
                            record_stat_error(&mut report, DiskUsageCategory::ScratchCaches, &e)
                        }
                    }
                }
            }
            Err((CleanupOutcome::SkippedMissing, _)) => {}
            Err((CleanupOutcome::RefusedSymlinkOrReparse, _)) => {
                if let Some(entry) = report.categories.get_mut(&DiskUsageCategory::ScratchCaches) {
                    entry.skipped_symlinks += 1;
                }
                mark_truncated(&mut report, DiskUsageCategory::ScratchCaches);
            }
            Err(_) => {
                mark_truncated(&mut report, DiskUsageCategory::ScratchCaches);
            }
        }
    }

    report.finalize_totals();
    report
}

fn mark_truncated(report: &mut DiskUsageBreakdown, cat: DiskUsageCategory) {
    report.status = BreakdownStatus::Partial;
    if let Some(entry) = report.categories.get_mut(&cat) {
        entry.truncated = true;
    }
}

fn record_stat_error(report: &mut DiskUsageBreakdown, cat: DiskUsageCategory, err: &io::Error) {
    match err.raw_os_error() {
        Some(libc::ELOOP) => {
            if let Some(entry) = report.categories.get_mut(&cat) {
                entry.skipped_symlinks += 1;
            }
        }
        Some(libc::EXDEV) => {
            report.status = BreakdownStatus::Partial;
            if let Some(entry) = report.categories.get_mut(&cat) {
                entry.skipped_cross_device += 1;
                entry.truncated = true;
            }
        }
        _ => mark_truncated(report, cat),
    }
}

struct WalkCtx<'a> {
    boundary: &'a MountBoundary,
    limits: &'a TraversalLimits,
    deadline: Instant,
    normalized_active: &'a BTreeSet<String>,
}

fn walk_breakdown_dir(
    dir_fd: OwnedFd,
    depth: usize,
    category: DiskUsageCategory,
    in_threads_root: bool,
    thread_id: Option<&str>,
    ctx: &WalkCtx<'_>,
    report: &mut DiskUsageBreakdown,
) {
    let Ok(entries) = read_dir_entries(dir_fd.as_raw_fd()) else {
        mark_truncated(report, category);
        return;
    };

    for cname in entries {
        if report.visited_entries >= ctx.limits.max_entries || Instant::now() >= ctx.deadline {
            mark_truncated(report, category);
            return;
        }
        report.visited_entries += 1;

        let st = match stat_child_confined(dir_fd.as_raw_fd(), &cname, ctx.boundary) {
            Ok(st) => st,
            Err(e) => {
                record_stat_error(report, category, &e);
                continue;
            }
        };

        let ftype = st.st_mode & libc::S_IFMT;
        if ftype == libc::S_IFLNK {
            if let Some(entry) = report.categories.get_mut(&category) {
                entry.skipped_symlinks += 1;
            }
            continue;
        }

        let name_str = cname.to_string_lossy();
        let child_thread: Option<String> = if in_threads_root && depth == 1 {
            if ftype == libc::S_IFDIR
                && !name_str.starts_with(".trash-")
                && !name_str.starts_with(".restore-staging-")
                && !name_str.starts_with(".restore-intent-")
                && is_valid_thread_id(&name_str)
            {
                Some(name_str.into_owned())
            } else {
                None
            }
        } else {
            thread_id.map(ToOwned::to_owned)
        };

        let child_cat = if depth == 2
            && category == DiskUsageCategory::ThreadDbsWal
            && child_thread.is_some()
            && cname.as_bytes() == b"blobs"
        {
            DiskUsageCategory::AttachmentsBlobs
        } else {
            category
        };

        match ftype {
            libc::S_IFREG => {
                let size = st.st_size.max(0) as u64;
                if let Some(entry) = report.categories.get_mut(&child_cat) {
                    entry.bytes = entry.bytes.saturating_add(size);
                    entry.file_count += 1;
                }
                if let Some(tid) = child_thread.as_deref() {
                    let is_active = ctx.normalized_active.contains(&tid.to_ascii_lowercase());
                    let t =
                        report
                            .threads
                            .entry(tid.to_owned())
                            .or_insert_with(|| ThreadDiskUsage {
                                thread_id: tid.to_owned(),
                                db_wal_bytes: 0,
                                blob_bytes: 0,
                                total_bytes: 0,
                                file_count: 0,
                                is_active,
                            });
                    if child_cat == DiskUsageCategory::AttachmentsBlobs {
                        t.blob_bytes = t.blob_bytes.saturating_add(size);
                    } else {
                        t.db_wal_bytes = t.db_wal_bytes.saturating_add(size);
                    }
                    t.total_bytes = t.total_bytes.saturating_add(size);
                    t.file_count += 1;
                }
            }
            libc::S_IFDIR => {
                if depth >= ctx.limits.max_depth.min(32) {
                    mark_truncated(report, child_cat);
                    continue;
                }
                match open_confined(
                    dir_fd.as_raw_fd(),
                    &cname,
                    libc::O_RDONLY | libc::O_DIRECTORY,
                    ctx.boundary,
                ) {
                    Ok(child_fd) => {
                        let Ok(opened_st) = fstat_fd(child_fd.as_raw_fd()) else {
                            mark_truncated(report, child_cat);
                            continue;
                        };
                        if opened_st.st_ino != st.st_ino || opened_st.st_dev != ctx.boundary.device
                        {
                            mark_truncated(report, child_cat);
                            continue;
                        }
                        if let Some(entry) = report.categories.get_mut(&child_cat) {
                            entry.dir_count += 1;
                        }
                        if in_threads_root
                            && depth == 1
                            && let Some(tid) = child_thread.as_deref()
                        {
                            let is_active =
                                ctx.normalized_active.contains(&tid.to_ascii_lowercase());
                            report.threads.entry(tid.to_owned()).or_insert_with(|| {
                                ThreadDiskUsage {
                                    thread_id: tid.to_owned(),
                                    db_wal_bytes: 0,
                                    blob_bytes: 0,
                                    total_bytes: 0,
                                    file_count: 0,
                                    is_active,
                                }
                            });
                        }
                        walk_breakdown_dir(
                            child_fd,
                            depth + 1,
                            child_cat,
                            false,
                            child_thread.as_deref(),
                            ctx,
                            report,
                        );
                    }
                    Err(e) => record_stat_error(report, child_cat, &e),
                }
            }
            _ => {}
        }
    }
}
