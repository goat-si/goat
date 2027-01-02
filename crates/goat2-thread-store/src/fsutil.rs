use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

use crate::error::{Result, StoreError};

/// Current UTC time as RFC 3339.
pub fn now_rfc3339() -> Result<String> {
    format_rfc3339(time::OffsetDateTime::now_utc())
}

/// A caller's line time as the store writes line times (RFC 3339 in UTC), with its instant for
/// comparisons. Anything that is not RFC 3339 is refused.
pub fn line_time(at: &str) -> Result<(String, time::OffsetDateTime)> {
    use time::format_description::well_known::Rfc3339;
    let parsed = time::OffsetDateTime::parse(at, &Rfc3339)
        .map_err(|e| StoreError::InvalidEvent(format!("line time {at:?} is not RFC 3339: {e}")))?
        .to_offset(time::UtcOffset::UTC);
    Ok((format_rfc3339(parsed)?, parsed))
}

fn format_rfc3339(at: time::OffsetDateTime) -> Result<String> {
    use time::format_description::well_known::Rfc3339;
    at.format(&Rfc3339)
        .map_err(|error| std::io::Error::other(error).into())
}

pub fn new_uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}

pub fn random_hex(n: usize) -> String {
    let s = uuid::Uuid::new_v4().simple().to_string();
    s[..n.min(s.len())].to_owned()
}

/// Cryptographically random 64-bit lowercase hex identifier (16 hex chars) sourced from the
/// OS CSPRNG backing `Uuid::new_v4()` (using 8 unmasked random bytes).
pub fn random_u64_hex() -> String {
    let b = *uuid::Uuid::new_v4().as_bytes();
    let value = u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[9], b[10]]);
    format!("{value:016x}")
}

/// Thread ids are folder names: 1-128 of `A-Z a-z 0-9 . _ -`, not starting with a dot (dot names are
/// reserved for the store's own entries such as `.trash-*`).
pub fn validate_thread_id(id: &str) -> Result<()> {
    let ok = !id.is_empty()
        && id.len() <= 128
        && !id.starts_with('.')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    if ok {
        Ok(())
    } else {
        Err(StoreError::InvalidThreadId(id.to_owned()))
    }
}

/// [validate_thread_id] for an id about to name a NEW thread folder: also refuses a Windows
/// device name on every platform, since thread folders move between hosts. Startup keeps using
/// [validate_thread_id], so a folder already named that way on Linux or macOS still loads.
pub fn validate_new_thread_id(id: &str) -> Result<()> {
    validate_thread_id(id)?;
    if is_windows_reserved_device_name(id) {
        return Err(StoreError::InvalidThreadId(id.to_owned()));
    }
    Ok(())
}

/// True when Windows opens `name` (one path segment) as an MS-DOS device instead of a file:
/// CON, PRN, AUX, NUL, COM1-COM9, LPT1-LPT9 with the superscript digits (COM\u{b9}, \u{b2},
/// \u{b3}), CONIN$ and CONOUT$, in any case, with or without an extension (`NUL.txt` and
/// `nul.tar.gz` are NUL), after Win32 drops trailing dots and spaces and the spaces before an
/// extension or a colon (`CON .txt`, `PRN:`). Win32 does this in every folder, so a write
/// "succeeds" into the device and creates nothing (fuck-powershell case reserved-dos-device-names).
/// Near names are ordinary: COM0, COM10, CON1, console.txt.
pub fn is_windows_reserved_device_name(name: &str) -> bool {
    let whole = name.trim_end_matches(['.', ' ']);
    let stem = whole[..whole.find(['.', ':']).unwrap_or(whole.len())].trim_end_matches(' ');
    let upper = stem.to_ascii_uppercase();
    match upper.as_str() {
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" => true,
        _ => upper
            .strip_prefix("COM")
            .or_else(|| upper.strip_prefix("LPT"))
            .is_some_and(|n| {
                matches!(
                    n,
                    "1" | "2"
                        | "3"
                        | "4"
                        | "5"
                        | "6"
                        | "7"
                        | "8"
                        | "9"
                        | "\u{b9}"
                        | "\u{b2}"
                        | "\u{b3}"
                )
            }),
    }
}

/// A file-name-safe version of `s` (at most 64 characters, never empty, never starting with a dot).
pub fn sanitize_name(s: &str) -> String {
    let mut out: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(64)
        .collect();
    if out.is_empty() {
        out.push('x');
    }
    out
}

/// Strategy used by [`clone_file_backup`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupMethod {
    /// APFS copy-on-write clone via `fclonefileat` (macOS).
    #[cfg_attr(
        not(target_os = "macos"),
        allow(
            dead_code,
            reason = "Clonefile variant is constructed on macOS APFS targets"
        )
    )]
    Clonefile,
    /// Staged byte-copy with explicit durable flush and atomic rename (Linux/Windows/non-APFS).
    CopyFallback,
}

/// Flushes file data and metadata to persistent storage.
///
/// Mirrors `goat2_host_kit::durable_fs::sync_file_durable` at layer 0:
/// - macOS: `fcntl(F_FULLFSYNC)` in an `EINTR` loop with direct `libc::fsync` fallback on
///   `ENOTSUP`/`EOPNOTSUPP`/`EINVAL`/`ENOTTY`.
/// - Windows: explicit `FlushFileBuffers`.
/// - Linux / other Unix: `File::sync_all()` (`fsync`).
#[cfg(target_os = "macos")]
pub fn sync_file_durable(file: &fs::File) -> io::Result<()> {
    use std::os::fd::AsRawFd;

    let fd = file.as_raw_fd();
    loop {
        // SAFETY: `fd` is a valid open descriptor borrowed from `file`.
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
            loop {
                // SAFETY: `fd` is a valid open descriptor borrowed from `file`.
                if unsafe { libc::fsync(fd) } == 0 {
                    return Ok(());
                }
                let fsync_err = io::Error::last_os_error();
                if fsync_err.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(fsync_err);
            }
        }
        return Err(err);
    }
}

/// Flushes file data and metadata on Windows via explicit `FlushFileBuffers`.
#[cfg(windows)]
pub fn sync_file_durable(file: &fs::File) -> io::Result<()> {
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

/// Flushes file data and metadata on Linux and other non-macOS Unix targets.
#[cfg(not(any(target_os = "macos", windows)))]
pub fn sync_file_durable(file: &fs::File) -> io::Result<()> {
    file.sync_all()
}

/// Atomically replaces `to` with `from` using `MOVEFILE_WRITE_THROUGH` on Windows.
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

    const MAX_RETRIES: u32 = 6;
    const RETRY_DELAY: Duration = Duration::from_millis(25);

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
    for attempt in 0..=MAX_RETRIES {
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
        if attempt < MAX_RETRIES && is_transient_lock(&err) {
            std::thread::sleep(RETRY_DELAY);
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

fn normalize_dir(dir: &Path) -> &Path {
    if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    }
}

/// fsync a directory so a create/rename inside it is durable. No-op where directories cannot be
/// opened for sync (Windows relies on `MOVEFILE_WRITE_THROUGH` in [`rename_durable`]).
pub fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        let handle = fs::File::open(normalize_dir(dir))?;
        sync_file_durable(&handle)
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(())
    }
}

/// Write `bytes` to `path` through a unique temp file in the same directory, then rename it over
/// `path`. With `fsync` the temp file is synced durably before the rename and the directory after
/// it. Temp files follow `.{name}.{pid}.{rand}.tmp` so crash-torn temps can be swept cleanly.
pub fn atomic_write(path: &Path, bytes: &[u8], fsync: bool) -> io::Result<()> {
    let dir = normalize_dir(
        path.parent()
            .ok_or_else(|| io::Error::other("path without a parent directory"))?,
    );
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| io::Error::other("path without a UTF-8 file name"))?;
    let tmp = dir.join(format!(
        ".{name}.{}.{}.tmp",
        std::process::id(),
        random_hex(8)
    ));
    let result = (|| {
        let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        file.write_all(bytes)?;
        if fsync {
            sync_file_durable(&file)?;
        }
        drop(file);
        if fsync {
            rename_durable(&tmp, path)?;
            sync_dir(dir)?;
        } else {
            fs::rename(&tmp, path)?;
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// The most a database copy moves before it asks again whether to go on.
pub const COPY_PIECE_BYTES: u64 = 4 * 1024 * 1024;

/// Copies the rest of `from` to `to` in pieces, asking `keep_going` before each one. No is an
/// [io::ErrorKind::Interrupted] error: what was copied so far is useless and the caller removes it.
pub fn copy_in_pieces(
    from: &mut fs::File,
    to: &mut fs::File,
    mut keep_going: impl FnMut() -> bool,
) -> io::Result<()> {
    use std::io::Read as _;
    loop {
        if !keep_going() {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "the copy was stopped",
            ));
        }
        if io::copy(&mut (&mut *from).take(COPY_PIECE_BYTES), to)? < COPY_PIECE_BYTES {
            return Ok(());
        }
    }
}

/// Creates a crash-safe copy-on-write backup of regular file `src` at `dst` (APFS `fclonefileat`
/// on macOS with `0o600` hardening and hardware flush; durable byte-copy fallback on Linux,
/// Windows, and non-APFS volumes, through [copy_in_pieces]). Mirrors `goat2_host_kit::durable_fs::clone_file_backup`.
pub fn clone_file_backup(
    src: &Path,
    dst: &Path,
    keep_going: impl FnMut() -> bool,
) -> io::Result<BackupMethod> {
    #[cfg(unix)]
    let mut src_file = {
        use std::os::unix::fs::OpenOptionsExt;
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(src)?
    };
    #[cfg(not(unix))]
    let mut src_file = {
        let meta = fs::symlink_metadata(src)?;
        if !meta.file_type().is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "backup source must be a regular file",
            ));
        }
        fs::File::open(src)?
    };
    if !src_file.metadata()?.file_type().is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "backup source must be a regular file",
        ));
    }
    match fs::symlink_metadata(dst) {
        Ok(meta) if meta.file_type().is_file() => {}
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "backup destination must not be a symlink or directory",
            ));
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(err),
    }

    let dir = normalize_dir(
        dst.parent()
            .ok_or_else(|| io::Error::other("backup destination without parent directory"))?,
    );
    let name = dst
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| io::Error::other("backup destination without UTF-8 file name"))?;
    let tmp = dir.join(format!(
        ".{name}.{}.{}.tmp",
        std::process::id(),
        random_hex(8)
    ));

    let staged = (|| -> io::Result<BackupMethod> {
        #[cfg(target_os = "macos")]
        if let Some(method) = try_macos_fclonefileat(&src_file, dir, &tmp)? {
            return Ok(method);
        }
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut dst_file = opts.open(&tmp)?;
        copy_in_pieces(&mut src_file, &mut dst_file, keep_going)?;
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
    sync_dir(dir)?;
    Ok(method)
}

#[cfg(target_os = "macos")]
fn try_macos_fclonefileat(
    src_file: &fs::File,
    dst_dir: &Path,
    tmp: &Path,
) -> io::Result<Option<BackupMethod>> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::PermissionsExt;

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

    // Re-open cloned file relative to `dir_fd` with O_RDONLY | O_NOFOLLOW so read-only sources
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
    let cloned = unsafe { fs::File::from_raw_fd(cloned_fd_raw) };
    cloned.set_permissions(fs::Permissions::from_mode(0o600))?;
    sync_file_durable(&cloned)?;
    drop(cloned);
    Ok(Some(BackupMethod::Clonefile))
}

#[cfg(test)]
mod tests {
    use super::is_windows_reserved_device_name as reserved;

    #[test]
    fn dos_device_names_match_the_documented_set() {
        for name in [
            "CON",
            "con",
            "Prn",
            "AUX",
            "nul",
            "COM1",
            "com9",
            "LPT1",
            "lpt9",
            "CONIN$",
            "conout$",
            "NUL.txt",
            "nul.tar.gz",
            "CON.",
            "nul. . ",
            "AUX ",
            "CON .txt",
            "PRN:",
            "COM1:x",
            "com\u{b9}",
            "COM\u{b2}.log",
            "lpt\u{b3}",
        ] {
            assert!(reserved(name), "{name}");
        }
        for name in [
            "",
            ".",
            "..",
            "COM0",
            "COM10",
            "LPT0",
            "CON1",
            "console.txt",
            "nullable",
            "AUXX",
            " CON",
            "xNUL",
            "COM",
            "LPT",
            "COM\u{b4}",
            "COM\u{b9}\u{b9}",
            "nul-abcd1234.txt",
        ] {
            assert!(!reserved(name), "{name}");
        }
    }
}

#[cfg(test)]
mod timestamp_tests {
    #[test]
    fn unrepresentable_rfc3339_year_returns_error() {
        let date = time::Date::from_calendar_date(-1, time::Month::January, 1).unwrap();
        assert!(super::format_rfc3339(date.midnight().assume_utc()).is_err());
    }

    #[test]
    fn atomic_write_and_clone_file_backup_roundtrip_without_leftover_temps() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("cards.sqlite");
        let dst = dir.path().join("cards.sqlite.pre-rebuild.bak");

        super::atomic_write(&src, b"payload-v1", true).unwrap();
        assert_eq!(std::fs::read(&src).unwrap(), b"payload-v1");

        super::atomic_write(&src, b"payload-v2", true).unwrap();
        assert_eq!(std::fs::read(&src).unwrap(), b"payload-v2");

        let method = super::clone_file_backup(&src, &dst, || true).unwrap();
        #[cfg(not(target_os = "macos"))]
        assert_eq!(method, super::BackupMethod::CopyFallback);
        #[cfg(target_os = "macos")]
        assert!(matches!(
            method,
            super::BackupMethod::Clonefile | super::BackupMethod::CopyFallback
        ));
        assert_eq!(std::fs::read(&dst).unwrap(), b"payload-v2");

        let leftovers: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".tmp"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "unexpected leftover temps: {leftovers:?}"
        );
    }
}
