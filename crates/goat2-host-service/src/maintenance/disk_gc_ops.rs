//! OS-level probes, sanitized bounded Git inspection, and Unix dirfd-anchored quarantine removal
//! backing [`super::disk_gc`].

use std::fs;
use std::io::{self, Read};
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use goat2_engine_api::spawn_guard::{NoConsoleWindow, spawn_locked};
use goat2_host_kit::safe_delete::safe_remove_dir_all;

use super::disk_gc::{DiskGcEnv, DiskGcOutcome};
use super::disk_gc_safety::{check_dir_locks_and_pids, scan_candidate_tree};

/// Hard wall-clock ceiling for read-only `git` safety checks so a slow/corrupt repo cannot hang GC.
const GIT_CMD_TIMEOUT: Duration = Duration::from_secs(5);
const GIT_POLL_STEP: Duration = Duration::from_millis(10);

/// Run a read-only `git` subcommand inside `worktree` with sanitized environment, disabled
/// fsmonitor/hooks/ext-protocols, Windows console hiding, process spawn lock, bounded timeout,
/// and constant-memory stdout draining. Returns `Ok(true)` iff stdout emitted at least one byte.
pub(super) fn run_sanitized_git_has_output(worktree: &Path, args: &[&str]) -> Result<bool, String> {
    let mut cmd = Command::new("git");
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

    let mut child =
        spawn_locked(|| cmd.spawn()).map_err(|err| format!("failed to spawn git: {err}"))?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| "git child missing piped stdout".to_owned())?;

    // Drain stdout in a fixed stack buffer so large output never deadlocks the pipe or bloats RAM.
    let reader = thread::spawn(move || -> io::Result<bool> {
        let mut saw_any = false;
        let mut buf = [0u8; 1024];
        loop {
            let n = stdout.read(&mut buf)?;
            if n == 0 {
                return Ok(saw_any);
            }
            saw_any = true;
        }
    });

    let deadline = Instant::now() + GIT_CMD_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = reader.join();
                    return Err("git safety check timed out".to_owned());
                }
                thread::sleep(GIT_POLL_STEP);
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return Err(format!("git wait failed: {err}"));
            }
        }
    };

    let saw_any = reader
        .join()
        .map_err(|_| "git stdout reader thread panicked".to_owned())?
        .map_err(|err| format!("failed reading git stdout: {err}"))?;

    if !status.success() {
        return Err(format!("git exited with {status}"));
    }
    Ok(saw_any)
}

/// Remove a verified candidate beneath `canon_root`.
///
/// On Unix, atomically renames the candidate into a sibling quarantine name via dirfd-anchored
/// `openat(O_NOFOLLOW | O_DIRECTORY)` + `renameat`, verifies device/inode identity and re-runs
/// tree/lock/PID safety checks on the quarantined entry (restoring non-destructively on mismatch),
/// and only then unlinks it.
pub(super) fn remove_candidate_quarantined(
    canon_root: &Path,
    canon_candidate: &Path,
    max_depth: usize,
    max_entries: usize,
    env: &dyn DiskGcEnv,
) -> Result<(), (DiskGcOutcome, String)> {
    #[cfg(unix)]
    {
        unix_quarantine::remove(canon_root, canon_candidate, max_depth, max_entries, env)
    }
    #[cfg(not(unix))]
    {
        check_dir_locks_and_pids(canon_candidate, env)?;
        scan_candidate_tree(
            canon_candidate,
            canon_candidate,
            max_depth,
            max_entries,
            env,
        )?;
        safe_remove_dir_all(canon_candidate, Some(canon_root))
            .map_err(|err| (DiskGcOutcome::Failed, format!("safe removal failed: {err}")))
    }
}

#[cfg(unix)]
mod unix_quarantine {
    use std::ffi::{CString, OsStr};
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::path::{Component, Path};

    use super::*;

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

    fn open_dir_nofollow(path: &Path) -> Result<DirFd, (DiskGcOutcome, String)> {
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
        Ok(DirFd(unsafe { OwnedFd::from_raw_fd(fd) }))
    }

    fn open_child_dir_nofollow(
        parent: RawFd,
        name: &CString,
    ) -> Result<DirFd, (DiskGcOutcome, String)> {
        // SAFETY: `parent` is an open directory fd and `name` is NUL-terminated.
        let fd = unsafe {
            libc::openat(
                parent,
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            let err = io::Error::last_os_error();
            let outcome = if matches!(err.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR)) {
                DiskGcOutcome::RefusedSymlink
            } else {
                DiskGcOutcome::RefusedOutsideRoot
            };
            return Err((outcome, format!("cannot traverse dirfd child: {err}")));
        }
        // SAFETY: `fd` is a newly opened descriptor owned exclusively by `DirFd`.
        Ok(DirFd(unsafe { OwnedFd::from_raw_fd(fd) }))
    }

    fn fstat_child_nofollow(
        parent: RawFd,
        name: &CString,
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

    fn restore_if_vacant(parent: RawFd, quarantine: &CString, original: &CString) {
        let mut st = std::mem::MaybeUninit::<libc::stat>::uninit();
        // SAFETY: probe destination with AT_SYMLINK_NOFOLLOW so we never overwrite a newer entry.
        let occupied = unsafe {
            libc::fstatat(
                parent,
                original.as_ptr(),
                st.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } == 0;
        if !occupied {
            // SAFETY: `parent` is a valid directory fd and both names are NUL-terminated.
            let _ =
                unsafe { libc::renameat(parent, quarantine.as_ptr(), parent, original.as_ptr()) };
        }
    }

    pub(super) fn remove(
        canon_root: &Path,
        canon_candidate: &Path,
        max_depth: usize,
        max_entries: usize,
        env: &dyn DiskGcEnv,
    ) -> Result<(), (DiskGcOutcome, String)> {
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

        let mut cur_fd = open_dir_nofollow(canon_root)?;
        for dir_part in &comps {
            cur_fd = open_child_dir_nofollow(cur_fd.raw(), dir_part)?;
        }

        let pre_st = fstat_child_nofollow(cur_fd.raw(), &leaf)?;
        if (pre_st.st_mode & libc::S_IFMT) == libc::S_IFLNK {
            return Err((
                DiskGcOutcome::RefusedSymlink,
                "refusing symlink swapped in before quarantine".to_owned(),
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
            restore_if_vacant(cur_fd.raw(), &quarantine_c, &leaf);
            (
                DiskGcOutcome::RefusedOutsideRoot,
                "candidate has no parent directory".to_owned(),
            )
        })?;
        let quarantine_path = parent_path.join(&quarantine_name);

        let verify = (|| -> Result<(), (DiskGcOutcome, String)> {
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
            check_dir_locks_and_pids(&quarantine_path, env)?;
            scan_candidate_tree(
                &quarantine_path,
                &quarantine_path,
                max_depth,
                max_entries,
                env,
            )?;
            Ok(())
        })();

        if let Err(err) = verify {
            restore_if_vacant(cur_fd.raw(), &quarantine_c, &leaf);
            return Err(err);
        }

        safe_remove_dir_all(&quarantine_path, Some(canon_root))
            .map_err(|err| (DiskGcOutcome::Failed, format!("safe removal failed: {err}")))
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
