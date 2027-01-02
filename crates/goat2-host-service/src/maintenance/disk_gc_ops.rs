//! OS-level probes, sanitized bounded Git inspection, and Unix dirfd-anchored quarantine +
//! mount-confined unlink backing [`super::disk_gc`].

use std::fs;
use std::io::{self, Read};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use goat2_engine_api::process::scrub_host_runtime_env;
use goat2_engine_api::spawn_guard::{NoConsoleWindow, ProcessTree, spawn_locked};

use super::disk_gc::{DiskGcEnv, DiskGcOutcome};
#[cfg(unix)]
use super::disk_gc_safety::{check_dir_locks_and_pids, scan_candidate_tree};

/// Hard wall-clock ceiling for read-only `git` safety checks so a slow/corrupt repo cannot hang GC.
const GIT_CMD_TIMEOUT: Duration = Duration::from_secs(5);
const GIT_POLL_STEP: Duration = Duration::from_millis(10);
const READER_DRAIN_GRACE: Duration = Duration::from_millis(150);

/// Run a read-only `git` subcommand inside `worktree` with scrubbed host runtime env, disabled
/// fsmonitor/ext-protocols, Windows console hiding, process spawn lock, whole-tree termination on
/// timeout/cancellation, and bounded stdout draining. Returns `Ok(true)` iff stdout emitted bytes.
pub(super) fn run_sanitized_git_has_output(
    worktree: &Path,
    args: &[&str],
    is_cancelled: &dyn Fn() -> bool,
) -> Result<bool, String> {
    if is_cancelled() {
        return Err("git safety check cancelled".to_owned());
    }
    let mut cmd = Command::new("git");
    scrub_host_runtime_env(&mut cmd);
    cmd.no_console_window()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env_remove("GIT_CONFIG_COUNT")
        .env_remove("GIT_CONFIG_GLOBAL")
        .env_remove("GIT_CONFIG_SYSTEM")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .arg("-C")
        .arg(worktree)
        .args([
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.untrackedCache=false",
            "-c",
            "protocol.ext.allow=never",
        ])
        .args(args);

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }

    let (mut child, tree) = ProcessTree::spawn_std(&mut cmd, |c| spawn_locked(|| c.spawn()))
        .map_err(|err| format!("failed to spawn git: {err}"))?;
    #[cfg(unix)]
    let child_pid = child.id();
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| "git child missing piped stdout".to_owned())?;

    // Drain stdout in a fixed stack buffer and report via channel so we never block in join().
    let (tx, rx) = mpsc::sync_channel::<io::Result<bool>>(1);
    let _reader = thread::spawn(move || {
        let mut saw_any = false;
        let mut buf = [0u8; 1024];
        let result = loop {
            match stdout.read(&mut buf) {
                Ok(0) => break Ok(saw_any),
                Ok(_) => saw_any = true,
                Err(err) => break Err(err),
            }
        };
        let _ = tx.send(result);
    });

    let kill_tree = |child: &mut std::process::Child, tree: &ProcessTree| {
        tree.close();
        #[cfg(unix)]
        if let Ok(pgid) = libc::pid_t::try_from(child_pid) {
            // SAFETY: child was spawned in its own process group (`process_group(0)`).
            let _ = unsafe { libc::kill(-pgid, libc::SIGKILL) };
        }
        let _ = child.kill();
        let _ = child.wait();
    };

    let deadline = Instant::now() + GIT_CMD_TIMEOUT;
    let status = loop {
        if is_cancelled() {
            kill_tree(&mut child, &tree);
            return Err("git safety check cancelled".to_owned());
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    kill_tree(&mut child, &tree);
                    return Err("git safety check timed out".to_owned());
                }
                thread::sleep(GIT_POLL_STEP);
            }
            Err(err) => {
                kill_tree(&mut child, &tree);
                return Err(format!("git wait failed: {err}"));
            }
        }
    };
    tree.close();

    let wait_budget = deadline
        .saturating_duration_since(Instant::now())
        .min(READER_DRAIN_GRACE);
    let saw_any = match rx.recv_timeout(wait_budget) {
        Ok(Ok(saw)) => saw,
        Ok(Err(err)) => return Err(format!("failed reading git stdout: {err}")),
        Err(_) => return Err("git stdout reader did not close in time".to_owned()),
    };

    if !status.success() {
        return Err(format!("git exited with {status}"));
    }
    Ok(saw_any)
}

/// Quarantines, re-verifies identity/mount-boundaries/staleness/locks/symlinks, and removes a
/// candidate beneath `canon_root`, returning the verified post-quarantine byte count.
///
/// Off Unix, fails closed with [`DiskGcOutcome::RefusedUnsupportedPlatform`] (dry-run reporting
/// remains available on all platforms).
#[allow(clippy::too_many_arguments)] // -- groups verified root, identity, TTL, and caps explicitly
pub(super) fn remove_candidate_quarantined(
    canon_root: &Path,
    canon_candidate: &Path,
    expected_id: (u64, u64),
    now: SystemTime,
    effective_min_age: Duration,
    max_depth: usize,
    max_entries: usize,
    env: &dyn DiskGcEnv,
) -> Result<u64, (DiskGcOutcome, String)> {
    #[cfg(unix)]
    {
        unix_quarantine::remove(
            canon_root,
            canon_candidate,
            expected_id,
            now,
            effective_min_age,
            max_depth,
            max_entries,
            env,
        )
    }
    #[cfg(not(unix))]
    {
        let _ = (
            canon_root,
            canon_candidate,
            expected_id,
            now,
            effective_min_age,
            max_depth,
            max_entries,
            env,
        );
        Err((
            DiskGcOutcome::RefusedUnsupportedPlatform,
            "dirfd-confined disk GC removal is only supported on Unix; dry-run reporting remains available"
                .to_owned(),
        ))
    }
}

#[cfg(unix)]
mod unix_quarantine {
    use std::ffi::{CStr, CString, OsStr};
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd, RawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::path::{Component, Path};

    use super::*;

    const KEPT_PREFIX: &str = ".goat2-gc-kept-";

    #[cfg(target_os = "macos")]
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct MountIdentity {
        fsid: [i32; 2],
        mount_point: Vec<u8>,
    }

    #[derive(Debug, Clone)]
    struct MountBoundary {
        device: libc::dev_t,
        #[cfg(target_os = "macos")]
        mount: MountIdentity,
    }

    struct DirFd(OwnedFd);

    impl DirFd {
        fn raw(&self) -> RawFd {
            self.0.as_raw_fd()
        }
    }

    fn to_cstr(os: &OsStr) -> Result<CString, (DiskGcOutcome, String)> {
        CString::new(os.as_bytes()).map_err(|_| {
            (
                DiskGcOutcome::RefusedOutsideRoot,
                "path component contains NUL byte".to_owned(),
            )
        })
    }

    #[cfg(target_os = "macos")]
    fn mount_identity(fd: RawFd) -> Result<MountIdentity, (DiskGcOutcome, String)> {
        // SAFETY: `libc::statfs` is plain-old-data; zero-initialization before `fstatfs` is valid.
        let mut s: libc::statfs = unsafe { std::mem::zeroed() };
        // SAFETY: `fd` is open and `s` is a valid out-pointer.
        if unsafe { libc::fstatfs(fd, &mut s) } != 0 {
            return Err((
                DiskGcOutcome::RefusedOutsideRoot,
                format!("fstatfs failed: {}", io::Error::last_os_error()),
            ));
        }
        // SAFETY: Darwin `fsid_t` has the exact layout of `[i32; 2]`.
        let fsid = unsafe { std::mem::transmute::<libc::fsid_t, [i32; 2]>(s.f_fsid) };
        let end = s.f_mntonname.iter().position(|&c| c == 0).ok_or_else(|| {
            (
                DiskGcOutcome::RefusedOutsideRoot,
                "unterminated mount point".to_owned(),
            )
        })?;
        let mount_point: Vec<u8> = s.f_mntonname[..end].iter().map(|&c| c as u8).collect();
        if mount_point.is_empty() {
            return Err((
                DiskGcOutcome::RefusedOutsideRoot,
                "empty mount point".to_owned(),
            ));
        }
        Ok(MountIdentity { fsid, mount_point })
    }

    fn open_root_with_boundary(
        path: &Path,
    ) -> Result<(DirFd, MountBoundary), (DiskGcOutcome, String)> {
        let c = to_cstr(path.as_os_str())?;
        // SAFETY: `c` is NUL-terminated and live for the duration of the syscall.
        let fd = unsafe {
            libc::open(
                c.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err((
                DiskGcOutcome::RefusedOutsideRoot,
                format!("cannot open root dirfd: {}", io::Error::last_os_error()),
            ));
        }
        // SAFETY: `fd` is a newly opened descriptor owned exclusively by `DirFd`.
        let dir = DirFd(unsafe { OwnedFd::from_raw_fd(fd) });
        let st = fstat_fd(dir.raw())?;
        #[cfg(target_os = "macos")]
        let mount = mount_identity(dir.raw())?;
        let boundary = MountBoundary {
            device: st.st_dev,
            #[cfg(target_os = "macos")]
            mount,
        };
        Ok((dir, boundary))
    }

    /// Open a child directory without following symlinks or crossing mounts (including same-device
    /// bind mounts on Linux via `SYS_openat2` `RESOLVE_NO_XDEV | RESOLVE_NO_SYMLINKS`, and macOS
    /// `fstatfs` `MountIdentity` verification). Never downgrades Linux `openat2` on error.
    fn open_child_dir_confined(
        parent: RawFd,
        name: &CStr,
        boundary: &MountBoundary,
    ) -> Result<DirFd, (DiskGcOutcome, String)> {
        #[cfg(target_os = "linux")]
        let fd = {
            #[repr(C)]
            struct OpenHow {
                flags: u64,
                mode: u64,
                resolve: u64,
            }
            const RESOLVE_NO_XDEV: u64 = 0x01;
            const RESOLVE_NO_SYMLINKS: u64 = 0x04;
            let how = OpenHow {
                flags: (libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW)
                    as u64,
                mode: 0,
                resolve: RESOLVE_NO_XDEV | RESOLVE_NO_SYMLINKS,
            };
            // SAFETY: `parent` is an open dirfd, `name` is NUL-terminated, `how` matches `open_how`.
            unsafe {
                libc::syscall(
                    libc::SYS_openat2,
                    parent,
                    name.as_ptr(),
                    &how,
                    std::mem::size_of::<OpenHow>(),
                ) as libc::c_int
            }
        };
        #[cfg(not(target_os = "linux"))]
        // SAFETY: `parent` is an open dirfd and `name` is NUL-terminated.
        let fd = unsafe {
            libc::openat(
                parent,
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            let err = io::Error::last_os_error();
            let outcome = match err.raw_os_error() {
                Some(libc::ELOOP | libc::ENOTDIR) => DiskGcOutcome::RefusedSymlink,
                Some(libc::EXDEV) => DiskGcOutcome::RefusedOutsideRoot,
                _ => DiskGcOutcome::RefusedOutsideRoot,
            };
            return Err((outcome, format!("confined dirfd open refused: {err}")));
        }
        // SAFETY: `fd` is a newly opened descriptor owned exclusively by `DirFd`.
        let dir = DirFd(unsafe { OwnedFd::from_raw_fd(fd) });
        let st = fstat_fd(dir.raw())?;
        if st.st_dev != boundary.device {
            return Err((
                DiskGcOutcome::RefusedOutsideRoot,
                "refusing cross-device mount boundary inside GC tree".to_owned(),
            ));
        }
        #[cfg(target_os = "macos")]
        if mount_identity(dir.raw())? != boundary.mount {
            return Err((
                DiskGcOutcome::RefusedOutsideRoot,
                "refusing nested mount boundary inside GC tree".to_owned(),
            ));
        }
        Ok(dir)
    }

    fn fstat_fd(fd: RawFd) -> Result<libc::stat, (DiskGcOutcome, String)> {
        let mut st = std::mem::MaybeUninit::<libc::stat>::uninit();
        // SAFETY: `fd` is a valid descriptor and `st` is writable.
        if unsafe { libc::fstat(fd, st.as_mut_ptr()) } != 0 {
            return Err((
                DiskGcOutcome::Failed,
                format!("fstat failed: {}", io::Error::last_os_error()),
            ));
        }
        // SAFETY: `fstat` succeeded and initialized `st`.
        Ok(unsafe { st.assume_init() })
    }

    fn fstat_child_nofollow(
        parent: RawFd,
        name: &CStr,
    ) -> Result<libc::stat, (DiskGcOutcome, String)> {
        let mut st = std::mem::MaybeUninit::<libc::stat>::uninit();
        // SAFETY: `parent` is a valid directory fd, `name` is NUL-terminated, `st` is writable.
        if unsafe {
            libc::fstatat(
                parent,
                name.as_ptr(),
                st.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } != 0
        {
            return Err((
                DiskGcOutcome::Failed,
                format!("fstatat failed: {}", io::Error::last_os_error()),
            ));
        }
        // SAFETY: `fstatat` succeeded and initialized `st`.
        Ok(unsafe { st.assume_init() })
    }

    /// Atomic non-overwriting rename; never replaces an existing entry at `original`.
    fn renameat_noreplace(parent: RawFd, from: &CStr, to: &CStr) -> io::Result<()> {
        #[cfg(target_os = "macos")]
        // SAFETY: `parent` is an open dirfd and both names are NUL-terminated.
        let rc = unsafe {
            libc::renameatx_np(
                parent,
                from.as_ptr(),
                parent,
                to.as_ptr(),
                libc::RENAME_EXCL,
            )
        };
        #[cfg(target_os = "linux")]
        // SAFETY: `parent` is an open dirfd and both names are NUL-terminated.
        let rc = unsafe {
            libc::syscall(
                libc::SYS_renameat2,
                parent,
                from.as_ptr(),
                parent,
                to.as_ptr(),
                1 as libc::c_uint, // RENAME_NOREPLACE
            )
        };
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let rc = {
            let _ = (parent, from, to);
            return Err(io::Error::from(io::ErrorKind::Unsupported));
        };
        if rc == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    fn restore_non_destructively(parent: RawFd, quarantine: &CStr, original: &CStr) {
        if renameat_noreplace(parent, quarantine, original).is_ok() {
            return;
        }
        if let Ok(kept) = CString::new(format!("{KEPT_PREFIX}{}", uuid::Uuid::new_v4().simple())) {
            // SAFETY: `parent` is an open dirfd and both names are NUL-terminated.
            let _ = unsafe { libc::renameat(parent, quarantine.as_ptr(), parent, kept.as_ptr()) };
        }
    }

    fn read_dir_cnames(dir_fd: RawFd) -> Result<Vec<CString>, (DiskGcOutcome, String)> {
        // SAFETY: `dup` creates an independent fd that `fdopendir`/`closedir` takes ownership of.
        let dup_fd = unsafe { libc::fcntl(dir_fd, libc::F_DUPFD_CLOEXEC, 0) };
        if dup_fd < 0 {
            return Err((
                DiskGcOutcome::Failed,
                format!("dup dirfd failed: {}", io::Error::last_os_error()),
            ));
        }
        // SAFETY: `dup_fd` is a valid owned directory fd transferred to `fdopendir`.
        let dir_ptr = unsafe { libc::fdopendir(dup_fd) };
        if dir_ptr.is_null() {
            let err = io::Error::last_os_error();
            // SAFETY: `fdopendir` failed so we still own `dup_fd`.
            unsafe {
                libc::close(dup_fd);
            }
            return Err((DiskGcOutcome::Failed, format!("fdopendir failed: {err}")));
        }
        let mut names = Vec::new();
        loop {
            // SAFETY: `dir_ptr` is a valid open `DIR*`; `readdir` returns NULL on EOF or error.
            let entry = unsafe { libc::readdir(dir_ptr) };
            if entry.is_null() {
                break;
            }
            // SAFETY: `d_name` is a NUL-terminated C string within the dirent returned by readdir.
            let cname = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
            if cname.to_bytes() == b"." || cname.to_bytes() == b".." {
                continue;
            }
            names.push(cname.to_owned());
        }
        // SAFETY: closes `dir_ptr` and its owned `dup_fd` exactly once.
        unsafe {
            libc::closedir(dir_ptr);
        }
        Ok(names)
    }

    struct MountVerifyCtx<'a> {
        boundary: &'a MountBoundary,
        max_depth: usize,
        max_entries: usize,
        visited: usize,
        env: &'a dyn DiskGcEnv,
    }

    /// Pre-unlink confined traversal checking every directory in the quarantined tree against
    /// same-device bind mounts and mount boundaries BEFORE any `unlinkat` call runs.
    fn verify_mounts_before_unlink(
        parent: RawFd,
        name: &CStr,
        depth: usize,
        ctx: &mut MountVerifyCtx<'_>,
    ) -> Result<(), (DiskGcOutcome, String)> {
        if ctx.env.is_cancelled() {
            return Err((
                DiskGcOutcome::Failed,
                "disk GC cancelled during pre-unlink mount verification".to_owned(),
            ));
        }
        ctx.visited += 1;
        if ctx.visited > ctx.max_entries {
            return Err((
                DiskGcOutcome::RefusedScanLimitExceeded,
                format!("quarantined tree exceeds max entries ({})", ctx.max_entries),
            ));
        }
        let st = fstat_child_nofollow(parent, name)?;
        if st.st_dev != ctx.boundary.device {
            return Err((
                DiskGcOutcome::RefusedOutsideRoot,
                "refusing cross-device entry inside quarantined tree".to_owned(),
            ));
        }
        if (st.st_mode & libc::S_IFMT) != libc::S_IFDIR {
            return Ok(());
        }
        if depth > ctx.max_depth {
            return Err((
                DiskGcOutcome::RefusedScanLimitExceeded,
                format!("quarantined tree exceeds max depth ({})", ctx.max_depth),
            ));
        }
        let child_dir = open_child_dir_confined(parent, name, ctx.boundary)?;
        let opened_st = fstat_fd(child_dir.raw())?;
        if opened_st.st_dev != st.st_dev || opened_st.st_ino != st.st_ino {
            return Err((
                DiskGcOutcome::RefusedSymlink,
                "directory identity changed during pre-unlink mount verification".to_owned(),
            ));
        }
        for child_name in read_dir_cnames(child_dir.raw())? {
            verify_mounts_before_unlink(child_dir.raw(), &child_name, depth + 1, ctx)?;
        }
        Ok(())
    }

    /// Bottom-up dirfd-confined unlink staying strictly within `boundary` and `max_depth`.
    fn unlink_confined_at(
        parent: RawFd,
        name: &CStr,
        boundary: &MountBoundary,
        depth: usize,
        max_depth: usize,
    ) -> Result<(), (DiskGcOutcome, String)> {
        let st = fstat_child_nofollow(parent, name)?;
        if st.st_dev != boundary.device {
            return Err((
                DiskGcOutcome::RefusedOutsideRoot,
                "refusing cross-device unlink boundary".to_owned(),
            ));
        }
        let ftype = st.st_mode & libc::S_IFMT;
        if ftype != libc::S_IFDIR {
            // SAFETY: `parent` is a valid dirfd; `unlinkat(..., 0)` never follows symlinks.
            if unsafe { libc::unlinkat(parent, name.as_ptr(), 0) } != 0 {
                return Err((
                    DiskGcOutcome::Failed,
                    format!("unlinkat failed: {}", io::Error::last_os_error()),
                ));
            }
            return Ok(());
        }
        if depth > max_depth {
            return Err((
                DiskGcOutcome::RefusedScanLimitExceeded,
                format!("quarantined unlink exceeded max depth ({max_depth})"),
            ));
        }
        let child_dir = open_child_dir_confined(parent, name, boundary)?;
        let opened_st = fstat_fd(child_dir.raw())?;
        if opened_st.st_dev != st.st_dev || opened_st.st_ino != st.st_ino {
            return Err((
                DiskGcOutcome::RefusedSymlink,
                "directory identity changed during confined unlink".to_owned(),
            ));
        }
        if (opened_st.st_mode & 0o700) != 0o700 {
            // SAFETY: `child_dir.raw()` is a verified open directory fd.
            let _ = unsafe { libc::fchmod(child_dir.raw(), (opened_st.st_mode & 0o7777) | 0o700) };
        }
        for child_name in read_dir_cnames(child_dir.raw())? {
            unlink_confined_at(child_dir.raw(), &child_name, boundary, depth + 1, max_depth)?;
        }
        drop(child_dir);
        // SAFETY: `parent` is an open dirfd and `name` is an empty verified subdirectory.
        if unsafe { libc::unlinkat(parent, name.as_ptr(), libc::AT_REMOVEDIR) } != 0 {
            return Err((
                DiskGcOutcome::Failed,
                format!(
                    "unlinkat(AT_REMOVEDIR) failed: {}",
                    io::Error::last_os_error()
                ),
            ));
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)] // -- groups verified root, identity, TTL, and caps
    pub(super) fn remove(
        canon_root: &Path,
        canon_candidate: &Path,
        expected_id: (u64, u64),
        now: SystemTime,
        effective_min_age: Duration,
        max_depth: usize,
        max_entries: usize,
        env: &dyn DiskGcEnv,
    ) -> Result<u64, (DiskGcOutcome, String)> {
        if env.is_cancelled() {
            return Err((
                DiskGcOutcome::Failed,
                "disk GC pass cancelled before quarantine".to_owned(),
            ));
        }
        let rel = canon_candidate.strip_prefix(canon_root).map_err(|_| {
            (
                DiskGcOutcome::RefusedOutsideRoot,
                "candidate outside canonical root".to_owned(),
            )
        })?;
        let mut comps = Vec::new();
        for comp in rel.components() {
            match comp {
                Component::Normal(part) => comps.push(to_cstr(part)?),
                _ => {
                    return Err((
                        DiskGcOutcome::RefusedOutsideRoot,
                        "candidate contains non-normal component".to_owned(),
                    ));
                }
            }
        }
        let leaf = comps.pop().ok_or_else(|| {
            (
                DiskGcOutcome::RefusedOutsideRoot,
                "candidate equals root".to_owned(),
            )
        })?;

        let (root_fd, boundary) = open_root_with_boundary(canon_root)?;
        let mut cur_fd = root_fd;
        for dir_part in &comps {
            cur_fd = open_child_dir_confined(cur_fd.raw(), dir_part, &boundary)?;
        }

        let pre_st = fstat_child_nofollow(cur_fd.raw(), &leaf)?;
        if pre_st.st_dev != boundary.device {
            return Err((
                DiskGcOutcome::RefusedOutsideRoot,
                "refusing candidate across mount boundary".to_owned(),
            ));
        }
        if (pre_st.st_mode & libc::S_IFMT) == libc::S_IFLNK {
            return Err((
                DiskGcOutcome::RefusedSymlink,
                "refusing symlink swapped in before quarantine".to_owned(),
            ));
        }
        #[allow(clippy::unnecessary_cast)] // -- libc::dev_t/ino_t widths vary across Unix targets
        let pre_id = (pre_st.st_dev as u64, pre_st.st_ino as u64);
        if expected_id != (0, 0) && pre_id != expected_id {
            return Err((
                DiskGcOutcome::RefusedSymlink,
                "candidate identity changed before quarantine rename (TOCTOU)".to_owned(),
            ));
        }

        let quarantine_name = format!(
            ".goat2-gc-quarantine-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        );
        let quarantine_c = to_cstr(OsStr::new(&quarantine_name))?;

        // SAFETY: `cur_fd` is a verified dirfd opened with O_NOFOLLOW; names are NUL-terminated.
        if unsafe {
            libc::renameat(
                cur_fd.raw(),
                leaf.as_ptr(),
                cur_fd.raw(),
                quarantine_c.as_ptr(),
            )
        } != 0
        {
            return Err((
                DiskGcOutcome::Failed,
                format!("quarantine renameat failed: {}", io::Error::last_os_error()),
            ));
        }

        let parent_path = canon_candidate.parent().ok_or_else(|| {
            restore_non_destructively(cur_fd.raw(), &quarantine_c, &leaf);
            (
                DiskGcOutcome::RefusedOutsideRoot,
                "candidate has no parent directory".to_owned(),
            )
        })?;
        let quarantine_path = parent_path.join(&quarantine_name);

        let verify = (|| -> Result<u64, (DiskGcOutcome, String)> {
            let post_st = fstat_child_nofollow(cur_fd.raw(), &quarantine_c)?;
            if post_st.st_dev != pre_st.st_dev
                || post_st.st_ino != pre_st.st_ino
                || (post_st.st_mode & libc::S_IFMT) != (pre_st.st_mode & libc::S_IFMT)
            {
                return Err((
                    DiskGcOutcome::RefusedSymlink,
                    "candidate identity changed during quarantine rename (TOCTOU)".to_owned(),
                ));
            }
            if env.is_cancelled() {
                return Err((
                    DiskGcOutcome::Failed,
                    "disk GC pass cancelled before mount verification".to_owned(),
                ));
            }
            let mut verify_ctx = MountVerifyCtx {
                boundary: &boundary,
                max_depth: max_depth.saturating_add(1),
                max_entries,
                visited: 0,
                env,
            };
            verify_mounts_before_unlink(cur_fd.raw(), &quarantine_c, 0, &mut verify_ctx)?;
            check_dir_locks_and_pids(&quarantine_path, env)?;
            let post_scan = scan_candidate_tree(
                &quarantine_path,
                &quarantine_path,
                max_depth,
                max_entries,
                env,
            )?;
            let age = post_scan
                .newest_mtime
                .and_then(|t| now.duration_since(t).ok())
                .ok_or_else(|| {
                    (
                        DiskGcOutcome::SkippedFresh,
                        "quarantined entry has missing or future mtime".to_owned(),
                    )
                })?;
            if age < effective_min_age {
                return Err((
                    DiskGcOutcome::SkippedFresh,
                    "quarantined entry was modified within TTL (restored)".to_owned(),
                ));
            }
            if env.is_cancelled() {
                return Err((
                    DiskGcOutcome::Failed,
                    "disk GC pass cancelled before unlink".to_owned(),
                ));
            }
            Ok(post_scan.bytes)
        })();

        let verified_bytes = match verify {
            Ok(bytes) => bytes,
            Err(err) => {
                restore_non_destructively(cur_fd.raw(), &quarantine_c, &leaf);
                return Err(err);
            }
        };

        let parent_raw = cur_fd.0.into_raw_fd();
        // SAFETY: re-wrap immediately into `OwnedFd` so it always closes on return.
        let owned_parent = unsafe { OwnedFd::from_raw_fd(parent_raw) };
        unlink_confined_at(
            owned_parent.as_raw_fd(),
            &quarantine_c,
            &boundary,
            0,
            max_depth.saturating_add(1),
        )?;
        Ok(verified_bytes)
    }
}

pub(super) fn os_is_pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    if pid == std::process::id() {
        return true;
    }
    #[cfg(unix)]
    {
        let Ok(raw_pid) = libc::pid_t::try_from(pid) else {
            return true;
        };
        // SAFETY: `kill(pid, 0)` performs a signal-free process existence probe only.
        if unsafe { libc::kill(raw_pid, 0) } == 0 {
            return true;
        }
        io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED, STILL_ACTIVE};
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        // SAFETY: `OpenProcess` + `GetExitCodeProcess` + `CloseHandle` inspect process liveness.
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return io::Error::last_os_error().raw_os_error()
                    == Some(ERROR_ACCESS_DENIED as i32);
            }
            let mut exit_code: u32 = 0;
            let ok = GetExitCodeProcess(handle, &mut exit_code);
            let _ = CloseHandle(handle);
            ok == 0 || exit_code == STILL_ACTIVE as u32
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
        true
    }
}

#[cfg(unix)]
pub(super) fn os_is_file_locked(path: &Path) -> bool {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path);
    match file {
        Ok(file) => {
            // SAFETY: `file` owns the valid descriptor for the duration of the non-blocking flock.
            let locked =
                unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0;
            if !locked {
                // SAFETY: releases the temporary probe lock before closing.
                let _ = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_UN) };
            }
            locked
        }
        Err(err) => err.kind() != io::ErrorKind::NotFound,
    }
}

#[cfg(windows)]
pub(super) fn os_is_file_locked(path: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    match fs::OpenOptions::new().read(true).share_mode(0).open(path) {
        Ok(_) => false,
        Err(err) => err.kind() != io::ErrorKind::NotFound,
    }
}

#[cfg(not(any(unix, windows)))]
pub(super) fn os_is_file_locked(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}
