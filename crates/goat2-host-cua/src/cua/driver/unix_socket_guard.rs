//! Hardened Unix domain socket directory verification, TOCTOU-free private dir creation, and
//! `flock` coordination (`G2-DSK-5` 1g).
//!
//! Ensures daemon Unix sockets are never created through symlinked or group/world-writable
//! (non-sticky) ancestor directories, never mutate permissions on `$XDG_RUNTIME_DIR`, and protect
//! `$TMPDIR` / `/tmp` fallback directories with `0700` permissions plus an advisory `flock`.

use std::ffi::CString;
use std::fs::{DirBuilder, File, OpenOptions};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};

/// Lockfile name created inside a fallback private directory (`$TMPDIR` or `/tmp`).
pub(crate) const PRIVATE_DIR_LOCK_FILE: &str = ".dir.lock";

fn current_euid() -> libc::uid_t {
    // SAFETY: geteuid has no preconditions and cannot fail.
    unsafe { libc::geteuid() }
}

fn perm_denied(msg: String) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, msg)
}

fn validate_absolute_clean_path(dir: &Path) -> io::Result<()> {
    if !dir.is_absolute()
        || dir
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "private directory path must be clean absolute: {}",
                dir.display()
            ),
        ));
    }
    Ok(())
}

fn check_ancestor_metadata(
    path: &Path,
    meta: &std::fs::Metadata,
    euid: libc::uid_t,
) -> io::Result<()> {
    if !meta.file_type().is_dir() {
        return Err(perm_denied(format!(
            "ancestor {} is not a directory",
            path.display()
        )));
    }
    let owner = meta.uid();
    if owner != 0 && owner != euid {
        return Err(perm_denied(format!(
            "ancestor {} is owned by uid {owner}, expected root or uid {euid}",
            path.display()
        )));
    }
    let mode = meta.mode();
    if (mode & 0o022) != 0 && (mode & 0o1000) == 0 {
        return Err(perm_denied(format!(
            "ancestor {} is group/world-writable without sticky bit (mode {:04o})",
            path.display(),
            mode & 0o7777
        )));
    }
    Ok(())
}

fn verify_ancestor_component(path: &Path, euid: libc::uid_t) -> io::Result<()> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        // On macOS, `/tmp` -> `private/tmp` and `/var` -> `private/var` are root-owned OS
        // symlinks; validate their resolved target while rejecting all other symlinks.
        #[cfg(target_os = "macos")]
        if (path == Path::new("/tmp") || path == Path::new("/var")) && meta.uid() == 0 {
            let resolved = std::fs::metadata(path)?;
            return check_ancestor_metadata(path, &resolved, euid);
        }
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("ancestor {} is a symlink", path.display()),
        ));
    }
    check_ancestor_metadata(path, &meta, euid)
}

/// Walks every ancestor from `/` up to `dir`'s parent and rejects any symlink component,
/// non-directory, ancestor not owned by `root` (uid 0) or `euid`, or group/world-writable
/// ancestor (`mode & 0o022 != 0`) lacking the sticky bit (`0o1000`, e.g. `/tmp`).
pub(crate) fn verify_ancestor_chain(dir: &Path) -> io::Result<()> {
    validate_absolute_clean_path(dir)?;
    let euid = current_euid();
    let Some(parent) = dir.parent() else {
        // `dir` is `/` itself.
        return verify_ancestor_component(dir, euid);
    };
    let mut cur = PathBuf::new();
    for component in parent.components() {
        cur.push(component.as_os_str());
        verify_ancestor_component(&cur, euid)?;
    }
    Ok(())
}

/// Verifies an existing private directory without ever mutating its permissions:
/// checks [verify_ancestor_chain] and ensures `symlink_metadata(dir)` is a non-symlink directory
/// owned by `euid` with exact `0700` permissions (`mode & 0o077 == 0` and owner `rwx`).
pub(crate) fn verify_existing_private_dir(dir: &Path) -> io::Result<()> {
    verify_ancestor_chain(dir)?;
    let meta = std::fs::symlink_metadata(dir)?;
    if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
        return Err(perm_denied(format!(
            "{} is not a real non-symlink directory",
            dir.display()
        )));
    }
    let euid = current_euid();
    if meta.uid() != euid {
        return Err(perm_denied(format!(
            "{} is owned by uid {}, expected uid {euid}",
            dir.display(),
            meta.uid()
        )));
    }
    let perms = meta.mode() & 0o777;
    if (perms & 0o077) != 0 || perms != 0o700 {
        return Err(perm_denied(format!(
            "{} has permissions {:04o}, expected 0700",
            dir.display(),
            perms
        )));
    }
    Ok(())
}

fn open_dir_nofollow(dir: &Path) -> io::Result<OwnedFd> {
    let c_path = CString::new(dir.as_os_str().as_bytes()).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("directory path contains NUL byte: {}", dir.display()),
        )
    })?;
    // SAFETY: `c_path` is a valid NUL-terminated C string; flags request read-only directory open
    // without following symlinks and with close-on-exec.
    let raw = unsafe {
        libc::open(
            c_path.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if raw < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `raw` is a valid newly opened file descriptor owned exclusively here.
    Ok(unsafe { OwnedFd::from_raw_fd(raw) })
}

fn fstat_fd(fd: &OwnedFd) -> io::Result<libc::stat> {
    // SAFETY: `libc::stat` is a plain C struct initialized by `fstat`.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: `fd` is open and `st` points to writable `libc::stat` storage.
    let rc = unsafe { libc::fstat(fd.as_raw_fd(), &mut st) };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(st)
}

/// Verifies the ancestor chain first (never creating through symlinks), creates missing
/// intermediate/leaf directories with mode `0700`, and verifies the leaf via an `O_NOFOLLOW`
/// descriptor (`fstat` + `fchmod` if needed, avoiding path-based TOCTOU).
pub(crate) fn create_and_verify_private_dir(dir: &Path) -> io::Result<()> {
    validate_absolute_clean_path(dir)?;
    let euid = current_euid();
    if let Some(parent) = dir.parent() {
        let mut cur = PathBuf::new();
        for component in parent.components() {
            cur.push(component.as_os_str());
            match std::fs::symlink_metadata(&cur) {
                Ok(_) => verify_ancestor_component(&cur, euid)?,
                Err(err) if err.kind() == io::ErrorKind::NotFound => {
                    let mut builder = DirBuilder::new();
                    builder.mode(0o700);
                    match builder.create(&cur) {
                        Ok(()) => {}
                        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                        Err(e) => return Err(e),
                    }
                    verify_ancestor_component(&cur, euid)?;
                }
                Err(err) => return Err(err),
            }
        }
    }

    let mut builder = DirBuilder::new();
    builder.mode(0o700);
    match builder.create(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }

    let fd = open_dir_nofollow(dir)?;
    let st = fstat_fd(&fd)?;
    if (st.st_mode & libc::S_IFMT) != libc::S_IFDIR || st.st_uid != euid {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{} is not a directory this user owns", dir.display()),
        ));
    }
    if (st.st_mode & 0o777) != 0o700 {
        // SAFETY: `fd` is an open directory owned by `euid`.
        let rc = unsafe { libc::fchmod(fd.as_raw_fd(), 0o700) };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// Held exclusive advisory `flock` on `<dir>/.dir.lock`.
///
/// Explicitly unlocks on [`Drop`] before closing the descriptor: a child forked concurrently by
/// another thread holds a duplicate of this open file description until `execve()` runs (even with
/// `O_CLOEXEC`), and `flock(2)` belongs to the open file description. Unlocking before close
/// releases the lock immediately instead of keeping it held until that child execs.
#[derive(Debug)]
pub(crate) struct PrivateDirFlock(File);

impl PrivateDirFlock {
    #[cfg(test)]
    pub(crate) fn as_file(&self) -> &File {
        &self.0
    }
}

impl Drop for PrivateDirFlock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// Opens `<dir>/.dir.lock` with `O_CREAT | O_RDWR | O_NOFOLLOW | O_CLOEXEC` (mode `0600`),
/// verifies it is a regular file owned by `euid`, and acquires an exclusive non-blocking `flock`.
pub(crate) fn acquire_private_dir_flock(dir: &Path) -> io::Result<PrivateDirFlock> {
    verify_existing_private_dir(dir)?;
    let lock_path = dir.join(PRIVATE_DIR_LOCK_FILE);
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&lock_path)?;

    // SAFETY: `libc::stat` is a plain C struct initialized by `fstat`.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: `file` holds an open file descriptor and `st` is valid writable storage.
    if unsafe { libc::fstat(file.as_raw_fd(), &mut st) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let euid = current_euid();
    if (st.st_mode & libc::S_IFMT) != libc::S_IFREG || st.st_uid != euid {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "lock file {} is not a regular file owned by uid {euid}",
                lock_path.display()
            ),
        ));
    }
    if (st.st_mode & 0o777) != 0o600 {
        // SAFETY: `file` is an open regular file owned by `euid`.
        if unsafe { libc::fchmod(file.as_raw_fd(), 0o600) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }

    loop {
        // SAFETY: `file` holds an open descriptor; `LOCK_EX | LOCK_NB` never blocks indefinitely.
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc == 0 {
            return Ok(PrivateDirFlock(file));
        }
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::Interrupted {
            continue;
        }
        return Err(err);
    }
}

/// Acquires [acquire_private_dir_flock] with a short bounded retry loop on `WouldBlock` so
/// concurrent same-host endpoint preparations serialize cleanly without deadlocking.
pub(crate) fn acquire_private_dir_flock_bounded(dir: &Path) -> io::Result<PrivateDirFlock> {
    const MAX_ATTEMPTS: usize = 128;
    for attempt in 0..MAX_ATTEMPTS {
        match acquire_private_dir_flock(dir) {
            Ok(file) => return Ok(file),
            Err(err) if err.kind() == io::ErrorKind::WouldBlock && attempt + 1 < MAX_ATTEMPTS => {
                std::thread::yield_now();
            }
            Err(err) => return Err(err),
        }
    }
    acquire_private_dir_flock(dir)
}

#[cfg(test)]
#[path = "unix_socket_guard_tests.rs"]
mod tests;
