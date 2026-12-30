//! Crash-safe atomic file writes, explicit platform durability barriers, stale temp cleanup,
//! and copy-on-write safety backups (APFS `fclonefileat` on macOS, durable copy fallback elsewhere).
//!
//! Durability ordering for every atomic write:
//! 1. Create a unique sibling temporary file exclusively (`O_EXCL` / `create_new(true)`).
//! 2. Write all payload bytes.
//! 3. Flush file data and metadata (`fcntl(F_FULLFSYNC)` on macOS, `FlushFileBuffers` on Windows,
//!    `fsync` on Linux/other Unix).
//! 4. Close the file handle before renaming (required on Windows).
//! 5. Atomically publish over the target (`fs::rename` on Unix; `MoveFileExW` with
//!    `MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH` and bounded transient-lock retry on Windows).
//! 6. Sync the parent directory on Unix (`sync_parent_dir`).
//!
//! Any failure before step 5 completes removes the temporary file so crash-torn temps do not leak.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

#[cfg(windows)]
pub mod windows_links;

/// Observable stages of [`write_file_atomic_observed`] for deterministic durability-ordering tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AtomicWriteStage {
    CreateTemp,
    WriteBytes,
    SyncFile,
    CloseFile,
    Rename,
    SyncParentDir,
    CleanupTemp,
}

/// Strategy used by [`clone_file_backup`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupMethod {
    /// APFS copy-on-write clone via `fclonefileat` (macOS).
    Clonefile,
    /// Staged byte-copy with explicit durable flush and atomic rename (Linux/Windows/non-APFS).
    CopyFallback,
}

/// Flushes file data and metadata to persistent storage.
///
/// - macOS: `fcntl(F_FULLFSYNC)` in an `EINTR` retry loop, falling back directly to `libc::fsync`
///   only when the underlying filesystem reports `ENOTSUP`/`EOPNOTSUPP`/`EINVAL`/`ENOTTY`.
/// - Windows: explicit `FlushFileBuffers` on the open writable handle.
/// - Linux / other Unix: `File::sync_all()` (`fsync`).
#[cfg(target_os = "macos")]
pub fn sync_file_durable(file: &File) -> io::Result<()> {
    use std::os::fd::AsRawFd;

    let fd = file.as_raw_fd();
    loop {
        // SAFETY: `fd` is a valid open descriptor borrowed from `file`, and `F_FULLFSYNC` takes no
        // additional arguments.
        if unsafe { libc::fcntl(fd, libc::F_FULLFSYNC) } == 0 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::Interrupted {
            continue;
        }
        if matches!(
            err.raw_os_error(),
            Some(libc::ENOTSUP | libc::EOPNOTSUPP | libc::EINVAL | libc::ENOTTY)
        ) {
            return fsync_fd_eintr(fd);
        }
        return Err(err);
    }
}

#[cfg(target_os = "macos")]
fn fsync_fd_eintr(fd: libc::c_int) -> io::Result<()> {
    loop {
        // SAFETY: `fd` is a valid open descriptor borrowed from the caller's `File`.
        if unsafe { libc::fsync(fd) } == 0 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::Interrupted {
            continue;
        }
        return Err(err);
    }
}

/// Flushes file data and metadata to persistent storage on Windows via explicit `FlushFileBuffers`.
#[cfg(windows)]
pub fn sync_file_durable(file: &File) -> io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::Storage::FileSystem::FlushFileBuffers;

    // SAFETY: `file` owns a valid open Win32 file handle across this call.
    let ok = unsafe { FlushFileBuffers(file.as_raw_handle() as HANDLE) };
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Flushes file data and metadata to persistent storage on Linux and other non-macOS Unix targets.
#[cfg(not(any(target_os = "macos", windows)))]
pub fn sync_file_durable(file: &File) -> io::Result<()> {
    file.sync_all()
}

/// Makes directory entries (creates, renames, unlinks) inside `dir` durable.
///
/// On Unix, opens `dir` (mapping an empty relative parent `""` to `"."`) and flushes it through
/// [`sync_file_durable`]. On Windows, directories cannot be flushed through read-only `File::open`
/// handles (`ERROR_ACCESS_DENIED`); rename durability is provided by [`rename_durable`]'s
/// `MOVEFILE_WRITE_THROUGH` flag instead.
#[cfg(unix)]
pub fn sync_parent_dir(dir: &Path) -> io::Result<()> {
    let resolved = normalize_dir(dir);
    let handle = File::open(resolved)?;
    sync_file_durable(&handle)
}

/// No-op on non-Unix targets where [`rename_durable`] provides the write-through durability barrier.
#[cfg(not(unix))]
pub fn sync_parent_dir(dir: &Path) -> io::Result<()> {
    let _ = dir;
    Ok(())
}

fn normalize_dir(dir: &Path) -> &Path {
    if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    }
}

/// Atomically replaces `to` with `from`.
///
/// On Unix, performs `fs::rename` (the caller must sync the parent directory afterwards).
/// On Windows, uses `MoveFileExW` with `MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH` and a
/// tightly bounded retry loop for transient antivirus/indexer sharing locks.
#[cfg(windows)]
pub fn rename_durable(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use std::time::Duration;
    use windows_sys::Win32::Foundation::{
        ERROR_ACCESS_DENIED, ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };

    // Exponential backoff totaling 1.5 s: fast initial retries for brief AV/indexer locks while
    // waiting out ~300 ms–1 s scanner holds without stalling permanent permission failures.
    const RETRY_DELAYS_MS: [u64; 10] = [25, 25, 50, 50, 100, 150, 200, 250, 300, 350];

    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<u16>>();
    let (from_w, to_w) = (wide(from), wide(to));
    let is_transient_lock = |err: &io::Error| {
        matches!(
            err.raw_os_error(),
            Some(code)
                if code == ERROR_ACCESS_DENIED as i32
                    || code == ERROR_SHARING_VIOLATION as i32
                    || code == ERROR_LOCK_VIOLATION as i32
        )
    };

    for attempt in 0..=RETRY_DELAYS_MS.len() {
        // SAFETY: `from_w` and `to_w` are NUL-terminated UTF-16 buffers valid across the call.
        let ok = unsafe {
            MoveFileExW(
                from_w.as_ptr(),
                to_w.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if ok != 0 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        if let Some(&delay_ms) = RETRY_DELAYS_MS.get(attempt)
            && is_transient_lock(&err)
        {
            std::thread::sleep(Duration::from_millis(delay_ms));
            continue;
        }
        return Err(err);
    }
    Err(io::Error::other("rename retry loop exhausted"))
}

/// Atomically replaces `to` with `from` on non-Windows targets.
#[cfg(not(windows))]
pub fn rename_durable(from: &Path, to: &Path) -> io::Result<()> {
    fs::rename(from, to)
}

fn sibling_temp_path(path: &Path) -> io::Result<(&Path, PathBuf)> {
    let dir =
        normalize_dir(path.parent().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "path has no parent dir")
        })?);
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty() && !n.contains('/') && !n.contains('\\'))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "path has no valid UTF-8 file name",
            )
        })?;
    let tmp = dir.join(format!(
        ".{name}.{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    Ok((dir, tmp))
}

#[cfg(windows)]
fn is_private_mode(mode: Option<u32>) -> bool {
    mode.is_some_and(|m| m & 0o077 == 0)
}

#[cfg(unix)]
fn open_exclusive_temp(tmp: &Path, mode: Option<u32>) -> io::Result<File> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let mut opts = OpenOptions::new();
    opts.write(true)
        .create_new(true)
        .custom_flags(libc::O_NOFOLLOW);
    if let Some(m) = mode {
        opts.mode(m);
    }
    let file = opts.open(tmp)?;
    if let Some(m) = mode {
        file.set_permissions(fs::Permissions::from_mode(m))?;
    }
    Ok(file)
}

#[cfg(windows)]
fn open_exclusive_temp(tmp: &Path, mode: Option<u32>) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };

    if is_private_mode(mode) {
        let pinned = crate::owner_acl::Pinned::create(tmp, crate::owner_acl::Kind::File)?;
        let file = OpenOptions::new()
            .write(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(tmp)?;
        if !pinned.same_file(&file)? {
            return Err(io::Error::other(format!(
                "{} changed while it was being opened",
                tmp.display()
            )));
        }
        return Ok(file);
    }

    OpenOptions::new()
        .write(true)
        .create_new(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(tmp)
}

#[cfg(not(any(unix, windows)))]
fn open_exclusive_temp(tmp: &Path, mode: Option<u32>) -> io::Result<File> {
    let _ = mode;
    OpenOptions::new().write(true).create_new(true).open(tmp)
}

/// Writes `bytes` to `path` atomically with strict durability ordering:
/// `create_new(tmp) -> write_all -> sync_file_durable -> close -> rename_durable -> sync_parent_dir`.
///
/// The parent directory of `path` must already exist. On any failure before rename completes, the
/// temporary file is unlinked.
pub fn write_file_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_file_atomic_observed(path, bytes, None, &mut |_| Ok(()))
}

/// Like [`write_file_atomic`], setting explicit POSIX permissions (e.g. `0o600`) on the staged
/// temporary file on Unix, and enforcing a protected owner-only DACL via [`crate::owner_acl::Pinned`]
/// before any bytes are written on Windows whenever `mode & 0o077 == 0` (fails closed on Windows
/// volumes without ACL support such as FAT32/exFAT).
pub fn write_file_atomic_with_mode(path: &Path, bytes: &[u8], mode: u32) -> io::Result<()> {
    write_file_atomic_observed(path, bytes, Some(mode), &mut |_| Ok(()))
}

/// Like [`write_file_atomic`], restricting the staged and published file to the current user alone:
/// `0o600` (`O_CREAT | O_EXCL | O_NOFOLLOW` + `fchmod`) on Unix and a protected owner-only DACL
/// (`crate::owner_acl::Pinned::create`) applied before any bytes are written on Windows (fails
/// closed on Windows volumes without ACL support such as FAT32/exFAT).
pub fn write_file_atomic_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_file_atomic_with_mode(path, bytes, 0o600)
}

fn ensure_parent_dir(path: &Path) -> io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    Ok(())
}

/// Ensures the parent directory exists, then writes `bytes` atomically via [`write_file_atomic`].
pub fn write_file_atomic_create_dirs(path: &Path, bytes: &[u8]) -> io::Result<()> {
    ensure_parent_dir(path)?;
    write_file_atomic(path, bytes)
}

/// Ensures the parent directory exists, then writes `bytes` atomically with `0o600` / owner ACL via
/// [`write_file_atomic_private`].
pub fn write_file_atomic_private_create_dirs(path: &Path, bytes: &[u8]) -> io::Result<()> {
    ensure_parent_dir(path)?;
    write_file_atomic_private(path, bytes)
}

/// Serializes `value` as JSON (pretty or compact), ensures parent dirs exist, and writes atomically.
pub fn write_json_atomic<T: serde::Serialize>(
    path: &Path,
    value: &T,
    pretty: bool,
) -> io::Result<()> {
    let body = if pretty {
        serde_json::to_vec_pretty(value)
    } else {
        serde_json::to_vec(value)
    }
    .map_err(io::Error::other)?;
    write_file_atomic_create_dirs(path, &body)
}

/// Like [`write_json_atomic`], with `0o600` / owner-only ACL via [`write_file_atomic_private`].
pub fn write_json_atomic_private<T: serde::Serialize>(
    path: &Path,
    value: &T,
    pretty: bool,
) -> io::Result<()> {
    let body = if pretty {
        serde_json::to_vec_pretty(value)
    } else {
        serde_json::to_vec(value)
    }
    .map_err(io::Error::other)?;
    write_file_atomic_private_create_dirs(path, &body)
}

/// Like [`write_file_atomic_private`], publishing `path` via atomic hard link only when `path`
/// does not already exist. Returns `Ok(true)` if written, `Ok(false)` if `path` already existed.
/// Once the hard link succeeds, a post-publish parent-directory sync failure is logged and does
/// not misreport the already-published file as unwritten.
pub fn write_file_atomic_private_if_absent(path: &Path, bytes: &[u8]) -> io::Result<bool> {
    if fs::symlink_metadata(path).is_ok() {
        return Ok(false);
    }
    let (dir, tmp) = sibling_temp_path(path)?;
    let staged = (|| -> io::Result<()> {
        let mut file = open_exclusive_temp(&tmp, Some(0o600))?;
        file.write_all(bytes)?;
        sync_file_durable(&file)?;
        drop(file);
        Ok(())
    })();
    if let Err(err) = staged {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    match fs::hard_link(&tmp, path) {
        Ok(()) => {
            let _ = fs::remove_file(&tmp);
            if let Err(error) = sync_parent_dir(dir) {
                tracing::warn!(
                    path = %path.display(),
                    %error,
                    "private file was published via hard link, but parent folder sync failed"
                );
            }
            Ok(true)
        }
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
            let _ = fs::remove_file(&tmp);
            Ok(false)
        }
        Err(err) => {
            let _ = fs::remove_file(&tmp);
            Err(err)
        }
    }
}

/// Like [`write_file_atomic`], separating a pre-rename failure (`Err(io::Error)`) from a
/// post-rename parent-directory sync failure (`Ok(Err(io::Error))`).
///
/// Callers that maintain an in-memory cache synchronized with disk (such as appearance settings)
/// can still advance in-memory state when the file has already been atomically published on disk.
pub fn write_file_atomic_then_sync_dir(
    path: &Path,
    bytes: &[u8],
    mode: Option<u32>,
) -> io::Result<io::Result<()>> {
    let (dir, tmp) = sibling_temp_path(path)?;
    let publish = (|| -> io::Result<()> {
        let mut file = open_exclusive_temp(&tmp, mode)?;
        file.write_all(bytes)?;
        sync_file_durable(&file)?;
        drop(file);
        rename_durable(&tmp, path)
    })();
    if let Err(err) = publish {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(sync_parent_dir(dir))
}

/// Like [`write_file_atomic`], invoking `observer` before each durability step so tests can prove
/// strict ordering and inject faults at any stage.
pub fn write_file_atomic_observed(
    path: &Path,
    bytes: &[u8],
    mode: Option<u32>,
    observer: &mut dyn FnMut(AtomicWriteStage) -> io::Result<()>,
) -> io::Result<()> {
    let (dir, tmp) = sibling_temp_path(path)?;
    let publish = (|| -> io::Result<()> {
        observer(AtomicWriteStage::CreateTemp)?;
        let mut file = open_exclusive_temp(&tmp, mode)?;
        observer(AtomicWriteStage::WriteBytes)?;
        file.write_all(bytes)?;
        observer(AtomicWriteStage::SyncFile)?;
        sync_file_durable(&file)?;
        observer(AtomicWriteStage::CloseFile)?;
        drop(file);
        observer(AtomicWriteStage::Rename)?;
        rename_durable(&tmp, path)
    })();
    if let Err(err) = publish {
        let _ = observer(AtomicWriteStage::CleanupTemp);
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    observer(AtomicWriteStage::SyncParentDir)?;
    sync_parent_dir(dir)?;
    Ok(())
}

/// Removes crash-torn temporary files in `dir` matching `prefix` and `suffix`, skipping symlinks
/// and non-regular entries. Use when the caller holds an exclusive lock on `dir`.
pub fn sweep_stale_temps(dir: &Path, prefix: &str, suffix: &str) -> io::Result<usize> {
    sweep_stale_temps_inner(dir, prefix, suffix, false)
}

/// Like [`sweep_stale_temps`], but inspects the embedded PID in `{prefix}{pid}.{nonce}{suffix}`
/// and skips files owned by a currently live process (including the current process) so concurrent
/// unlocked writers never lose in-flight staged files.
pub fn sweep_stale_temps_if_pid_dead(dir: &Path, prefix: &str, suffix: &str) -> io::Result<usize> {
    sweep_stale_temps_inner(dir, prefix, suffix, true)
}

fn sweep_stale_temps_inner(
    dir: &Path,
    prefix: &str,
    suffix: &str,
    check_pid_liveness: bool,
) -> io::Result<usize> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(err) => return Err(err),
    };
    let mut removed = 0usize;
    for entry in entries {
        let entry = entry?;
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        if !(name.starts_with(prefix) && name.ends_with(suffix)) {
            continue;
        }
        if name.len() <= prefix.len().saturating_add(suffix.len()) {
            continue;
        }
        if check_pid_liveness {
            let Some(pid) = parse_embedded_pid(name, prefix, suffix) else {
                continue;
            };
            if is_process_alive(pid) {
                continue;
            }
        }
        let path = entry.path();
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            Err(err) => return Err(err),
        };
        if !meta.file_type().is_file() {
            continue;
        }
        match fs::remove_file(&path) {
            Ok(()) => removed += 1,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
    }
    if removed > 0 {
        sync_parent_dir(dir)?;
    }
    Ok(removed)
}

fn parse_embedded_pid(name: &str, prefix: &str, suffix: &str) -> Option<u32> {
    let middle = name.strip_prefix(prefix)?.strip_suffix(suffix)?;
    let (pid_str, _) = middle.split_once('.')?;
    pid_str.parse::<u32>().ok().filter(|&pid| pid > 0)
}

fn is_process_alive(pid: u32) -> bool {
    if pid == std::process::id() {
        return true;
    }
    #[cfg(unix)]
    {
        let Ok(raw_pid) = libc::pid_t::try_from(pid) else {
            return true;
        };
        // SAFETY: `kill(pid, 0)` performs a signal-free liveness check only.
        if unsafe { libc::kill(raw_pid, 0) } == 0 {
            return true;
        }
        io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        // SAFETY: `OpenProcess` + `GetExitCodeProcess` + `CloseHandle` inspect process liveness.
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return io::Error::last_os_error().raw_os_error()
                    == Some(windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED as i32);
            }
            let mut exit_code: u32 = 0;
            let ok = GetExitCodeProcess(handle, &mut exit_code);
            let _ = CloseHandle(handle);
            // Fail safe: if querying an open handle fails, treat the process as alive.
            ok == 0 || exit_code == STILL_ACTIVE as u32
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
        true
    }
}

/// Creates a crash-safe copy-on-write safety backup of regular file `src` at `dst`.
///
/// - Refuses symlinks at `src` (opened with `O_NOFOLLOW` on Unix and verified via open-fd metadata)
///   and refuses symlinks or non-regular files at `dst`.
/// - On macOS APFS, clones via `fclonefileat` into a sibling temporary file, enforces `0o600`
///   permissions, flushes via [`sync_file_durable`], atomically publishes via [`rename_durable`],
///   and syncs the parent directory.
/// - On Linux, Windows, or non-APFS macOS volumes, falls back cleanly to a staged durable byte-copy
///   (`0o600` on Unix) with [`sync_file_durable`], [`rename_durable`], and [`sync_parent_dir`].
pub fn clone_file_backup(src: &Path, dst: &Path) -> io::Result<BackupMethod> {
    clone_file_backup_inner(src, dst, false)
}

#[cfg(test)]
pub(crate) fn clone_file_backup_force_copy(src: &Path, dst: &Path) -> io::Result<BackupMethod> {
    clone_file_backup_inner(src, dst, true)
}

fn open_source_regular_file(src: &Path) -> io::Result<File> {
    #[cfg(unix)]
    let file = {
        use std::os::unix::fs::OpenOptionsExt;
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(src)?
    };
    #[cfg(not(unix))]
    let file = {
        let meta = fs::symlink_metadata(src)?;
        if !meta.file_type().is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "backup source must be a regular file",
            ));
        }
        File::open(src)?
    };
    if !file.metadata()?.file_type().is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "backup source must be a regular file",
        ));
    }
    Ok(file)
}

fn reject_unsafe_backup_dst(dst: &Path) -> io::Result<()> {
    match fs::symlink_metadata(dst) {
        Ok(meta) if meta.file_type().is_file() => Ok(()),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "backup destination must not be a symlink or directory",
        )),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

fn clone_file_backup_inner(src: &Path, dst: &Path, force_copy: bool) -> io::Result<BackupMethod> {
    let mut src_file = open_source_regular_file(src)?;
    reject_unsafe_backup_dst(dst)?;
    let (dst_dir, tmp) = sibling_temp_path(dst)?;
    fs::create_dir_all(dst_dir)?;

    let staged = (|| -> io::Result<BackupMethod> {
        #[cfg(target_os = "macos")]
        if !force_copy && let Some(method) = try_macos_fclonefileat(&src_file, dst_dir, &tmp)? {
            return Ok(method);
        }
        #[cfg(not(target_os = "macos"))]
        let _ = force_copy;

        let mut dst_file = open_exclusive_temp(&tmp, Some(0o600))?;
        io::copy(&mut src_file, &mut dst_file)?;
        sync_file_durable(&dst_file)?;
        drop(dst_file);
        Ok(BackupMethod::CopyFallback)
    })();

    let method = match staged {
        Ok(method) => method,
        Err(err) => {
            let _ = fs::remove_file(&tmp);
            return Err(err);
        }
    };

    if let Err(err) = rename_durable(&tmp, dst) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    sync_parent_dir(dst_dir)?;
    Ok(method)
}

#[cfg(target_os = "macos")]
fn try_macos_fclonefileat(
    src_file: &File,
    dst_dir: &Path,
    tmp: &Path,
) -> io::Result<Option<BackupMethod>> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::PermissionsExt;

    // Best-effort flush of dirty source pages before cloning; if the source mount rejects sync,
    // fall back to staged byte-copy cleanly.
    if sync_file_durable(src_file).is_err() {
        return Ok(None);
    }

    let tmp_name = tmp
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "temp path missing name"))?;
    let dir_c = CString::new(dst_dir.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL byte in backup dir"))?;
    let tmp_c = CString::new(tmp_name.as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL byte in temp name"))?;

    // Open destination directory without O_NOFOLLOW so symlinked roots like macOS `/tmp` work;
    // symlink refusal is enforced on `src`, `tmp`, and `dst`.
    // SAFETY: valid NUL-terminated path with O_RDONLY | O_DIRECTORY | O_CLOEXEC.
    let dir_fd_raw = unsafe {
        libc::open(
            dir_c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if dir_fd_raw < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `dir_fd_raw >= 0` is a newly opened descriptor owned here.
    let dir_fd = unsafe { OwnedFd::from_raw_fd(dir_fd_raw) };

    // SAFETY: `src_file` and `dir_fd` are valid open descriptors and `tmp_c` is NUL-terminated.
    let rc =
        unsafe { libc::fclonefileat(src_file.as_raw_fd(), dir_fd.as_raw_fd(), tmp_c.as_ptr(), 0) };
    if rc != 0 {
        let err = io::Error::last_os_error();
        if matches!(
            err.raw_os_error(),
            Some(
                libc::ENOTSUP
                    | libc::EOPNOTSUPP
                    | libc::EXDEV
                    | libc::EINVAL
                    | libc::ENOSYS
                    | libc::ENOTTY
                    | libc::EPERM
                    | libc::EACCES
            )
        ) {
            return Ok(None);
        }
        return Err(err);
    }

    // Re-open the cloned file relative to `dir_fd` with O_RDONLY | O_NOFOLLOW so read-only sources
    // (`0o400`/`0o444`) succeed and no path re-traversal occurs before fchmod(0o600) + F_FULLFSYNC.
    // SAFETY: `dir_fd` is a valid directory descriptor and `tmp_c` is NUL-terminated.
    let cloned_fd_raw = unsafe {
        libc::openat(
            dir_fd.as_raw_fd(),
            tmp_c.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if cloned_fd_raw < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `cloned_fd_raw >= 0` is a newly opened descriptor owned by `cloned`.
    let cloned = unsafe { File::from_raw_fd(cloned_fd_raw) };
    cloned.set_permissions(fs::Permissions::from_mode(0o600))?;
    sync_file_durable(&cloned)?;
    drop(cloned);
    Ok(Some(BackupMethod::Clonefile))
}

/// Checks that `dir` is a regular directory without following a symlink at `dir`.
///
/// Returns `Ok(false)` when `dir` does not exist, `Ok(true)` when it is a regular directory, and
/// `Err(InvalidInput)` when `dir` is a symlink or non-directory.
pub fn ensure_regular_dir_nofollow(dir: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(dir) {
        Ok(meta) if meta.file_type().is_dir() => Ok(true),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path must be a regular directory (symlinks are not allowed)",
        )),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err),
    }
}

/// Reads a single regular UTF-8 file `file_name` directly inside `dir` without following symlinks
/// at `dir` or `file_name`, rejecting non-regular files and payloads larger than `max_bytes`.
pub fn read_confined_utf8_file(
    dir: &Path,
    file_name: &str,
    max_bytes: usize,
) -> io::Result<String> {
    use std::io::Read;

    if file_name.is_empty()
        || file_name == "."
        || file_name == ".."
        || file_name.contains('/')
        || file_name.contains('\\')
        || file_name.contains('\0')
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "file name must be a single path component",
        ));
    }

    let file = open_confined_regular_file(dir, file_name)?;
    let mut buf = Vec::new();
    file.take(max_bytes.saturating_add(1) as u64)
        .read_to_end(&mut buf)?;
    if buf.len() > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file exceeds maximum allowed size",
        ));
    }
    String::from_utf8(buf)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "file is not valid UTF-8"))
}

#[cfg(unix)]
fn open_confined_regular_file(dir: &Path, file_name: &str) -> io::Result<File> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;

    let dir_c = CString::new(dir.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "directory path contains NUL"))?;
    let name_c = CString::new(file_name.as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "file name contains NUL"))?;

    // SAFETY: `dir_c` is NUL-terminated; O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC refuses symlinked
    // directories without path traversal after open.
    let dir_fd_raw = unsafe {
        libc::open(
            dir_c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if dir_fd_raw < 0 {
        let err = io::Error::last_os_error();
        if matches!(err.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR)) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "directory must be a regular directory (symlinks are not allowed)",
            ));
        }
        return Err(err);
    }
    // SAFETY: `dir_fd_raw >= 0` is a newly opened descriptor owned here.
    let dir_fd = unsafe { OwnedFd::from_raw_fd(dir_fd_raw) };

    // SAFETY: `dir_fd` is a valid directory fd and `name_c` is a NUL-terminated single component.
    // O_NOFOLLOW refuses symlinks; O_NONBLOCK prevents blocking if target is a FIFO before fstat.
    let file_fd_raw = unsafe {
        libc::openat(
            dir_fd.as_raw_fd(),
            name_c.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
        )
    };
    if file_fd_raw < 0 {
        let err = io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::ELOOP) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "file must be a regular file (symlinks are not allowed)",
            ));
        }
        return Err(err);
    }
    // SAFETY: `file_fd_raw >= 0` is a newly opened descriptor owned by `file`.
    let file = unsafe { File::from_raw_fd(file_fd_raw) };
    if !file.metadata()?.file_type().is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "file must be a regular file",
        ));
    }
    Ok(file)
}

#[cfg(windows)]
fn pin_regular_dir(dir: &Path) -> io::Result<File> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };

    // MS-FSA 2.1.5.1.2.2: Windows enforces delete-sharing conflicts only when a handle requests a
    // data right (FILE_LIST_DIRECTORY on a directory), not FILE_READ_ATTRIBUTES alone. Omitting
    // FILE_SHARE_DELETE pins `dir` against rename/replacement while this handle stays open.
    let dir_handle = OpenOptions::new()
        .access_mode(FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(dir)?;
    let dir_meta = dir_handle.metadata()?;
    if !dir_meta.is_dir() || (dir_meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "directory must be a regular directory (symlinks are not allowed)",
        ));
    }
    Ok(dir_handle)
}

#[cfg(windows)]
fn open_confined_regular_file(dir: &Path, file_name: &str) -> io::Result<File> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
    };

    let dir_handle = pin_regular_dir(dir)?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(dir.join(file_name))?;
    let file_meta = file.metadata()?;
    drop(dir_handle);
    if !file_meta.is_file()
        || (file_meta.file_attributes() & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY))
            != 0
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "file must be a regular file (symlinks are not allowed)",
        ));
    }
    Ok(file)
}

#[cfg(not(any(unix, windows)))]
fn open_confined_regular_file(_dir: &Path, _file_name: &str) -> io::Result<File> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "confined no-follow file reads are not supported on this platform",
    ))
}

#[cfg(test)]
#[path = "durable_fs_tests.rs"]
mod tests;
