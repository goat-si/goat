//! The host-free probes behind a bot's durable waits (goat2-host-core `bot::waits`): whether a
//! file exists or changed and whether a process is gone, read without following a swapped path
//! into a protected folder (`secrets`, `.ssh`, `.aws`, `.gnupg`, keychains), and the checks on a
//! wait's TTL, text and path.

use std::{fs, path::Path};

use serde::{Deserialize, Serialize};

/// What a file looked like when a wait last read it (`file_changed` compares two).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fingerprint {
    pub exists: bool,
    pub len: u64,
    pub mtime_ns: Option<u128>,
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

// A Linux process name is parenthesized and may itself contain `)` and spaces. Fields after the
// final closing parenthesis begin with field 3 (state); starttime is field 22.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn parse_proc_start_id(stat: &str) -> Option<u64> {
    let (_, fields) = stat.rsplit_once(')')?;
    fields.split_whitespace().nth(19)?.parse().ok()
}

pub fn process_is_gone(recorded: Option<u64>, current: Option<u64>) -> bool {
    recorded != current || current.is_none()
}

pub fn validate_ttl(ttl: Option<u64>) -> Result<u64, &'static str> {
    let ttl = ttl.unwrap_or(24 * 3600);
    if (60..=168 * 3600).contains(&ttl) {
        Ok(ttl)
    } else {
        Err("ttlSeconds must be between 60 and 604800")
    }
}

pub fn validate_text(text: &str) -> Result<(), &'static str> {
    if text.is_empty() || text.len() > 1024 {
        Err("text must contain 1 to 1024 bytes")
    } else {
        Ok(())
    }
}

// Resolve symlinks in the nearest existing ancestor and normalize the remaining path.
fn resolve_path(path: &Path) -> std::io::Result<std::path::PathBuf> {
    resolve_path_inner(path, 0)
}

fn resolve_path_inner(path: &Path, depth: usize) -> std::io::Result<std::path::PathBuf> {
    use std::path::Component;
    if depth >= 40 {
        return Err(std::io::Error::other("too many symlinks"));
    }
    let mut ancestor = path;
    let mut tail = Vec::new();
    let mut resolved = loop {
        match fs::canonicalize(ancestor) {
            Ok(path) => break path,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                match fs::symlink_metadata(ancestor) {
                    Ok(meta) if meta.file_type().is_symlink() => {
                        let target = fs::read_link(ancestor)?;
                        let mut next = if target.is_absolute() {
                            target
                        } else {
                            ancestor
                                .parent()
                                .ok_or_else(|| std::io::Error::other("symlink has no parent"))?
                                .join(target)
                        };
                        for part in tail.iter().rev() {
                            next.push(part);
                        }
                        return resolve_path_inner(&next, depth + 1);
                    }
                    Ok(_) => return Err(err),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e),
                }
                let name = ancestor.file_name().ok_or(err)?;
                tail.push(name.to_os_string());
                ancestor = ancestor
                    .parent()
                    .ok_or_else(|| std::io::Error::other("no existing ancestor"))?;
            }
            Err(err) => return Err(err),
        }
    };
    for part in tail.iter().rev() {
        for component in Path::new(part).components() {
            match component {
                Component::Normal(name) => resolved.push(name),
                Component::ParentDir => {
                    resolved.pop();
                }
                Component::CurDir => {}
                _ => return Err(std::io::Error::other("invalid path component")),
            }
        }
    }
    Ok(resolved)
}

pub fn validate_file_path(path: &Path, data_dir: &Path) -> Result<(), &'static str> {
    let home = home_dir().ok_or("home directory unavailable")?;
    validate_file_path_with_home(path, data_dir, &home)
}

pub fn home_dir() -> Option<std::path::PathBuf> {
    goat2_engine_api::home::host_home()
}

fn validate_file_path_with_home(
    path: &Path,
    data_dir: &Path,
    home: &Path,
) -> Result<(), &'static str> {
    if !path.is_absolute() {
        return Err("path must be absolute");
    }
    let resolved = resolve_path(path).map_err(|_| "path cannot be resolved")?;
    let denied = denied_roots(data_dir, home)?;
    for root in denied {
        if path_is_under(&resolved, &root) {
            return Err("protected path");
        }
    }
    Ok(())
}

fn denied_roots(data_dir: &Path, home: &Path) -> Result<Vec<std::path::PathBuf>, &'static str> {
    let homes = std::iter::once(home.to_owned());
    #[cfg(windows)]
    let homes = homes.chain(goat2_engine_api::home::protected_homes());
    let roots = std::iter::once(data_dir.join("secrets")).chain(homes.flat_map(|h| {
        [
            h.join(".ssh"),
            h.join(".aws"),
            h.join(".gnupg"),
            h.join("Library/Keychains"),
        ]
    }));
    let mut denied = Vec::new();
    for root in roots {
        denied.push(resolve_path(&root).map_err(|_| "protected path cannot be resolved")?);
        denied.push(root);
    }
    Ok(denied)
}

#[cfg(not(windows))]
fn path_is_under(path: &Path, root: &Path) -> bool {
    path.starts_with(root)
}

#[cfg(windows)]
fn path_is_under(path: &Path, root: &Path) -> bool {
    let mut path = path.components();
    root.components().all(|root| {
        path.next().is_some_and(|part| {
            part.as_os_str().to_string_lossy().to_lowercase()
                == root.as_os_str().to_string_lossy().to_lowercase()
        })
    })
}

// The descriptor path is already resolved by the kernel. Do not canonicalize it again: an
// attacker could replace a component between readlink/F_GETPATH and that second resolution.
fn validate_opened_path(
    path: &Path,
    data_dir: &Path,
    home: &Path,
    captured: &[std::path::PathBuf],
) -> Result<(), &'static str> {
    if !path.is_absolute() {
        return Err("opened path is not absolute");
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::ffi::OsStrExt;
        if path.as_os_str().as_bytes().ends_with(b" (deleted)") {
            return Err("opened path was deleted");
        }
    }
    let current = denied_roots(data_dir, home)?;
    for root in captured.iter().chain(&current) {
        if path_is_under(path, root) {
            return Err("protected path");
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub fn process_start(pid: u32) -> std::io::Result<Option<u64>> {
    match fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => parse_proc_start_id(&stat)
            .map(Some)
            .ok_or_else(|| std::io::Error::other("invalid process stat")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

#[cfg(target_os = "macos")]
pub fn process_start(pid: u32) -> std::io::Result<Option<u64>> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>();
    let n = unsafe {
        libc::proc_pidinfo(
            pid as i32,
            libc::PROC_PIDTBSDINFO,
            0,
            (&mut info as *mut libc::proc_bsdinfo).cast(),
            size as i32,
        )
    };
    if n as usize == size {
        return Ok(Some(
            info.pbi_start_tvsec
                .saturating_mul(1_000_000)
                .saturating_add(info.pbi_start_tvusec),
        ));
    }
    let e = std::io::Error::last_os_error();
    if e.raw_os_error() == Some(libc::ESRCH) {
        Ok(None)
    } else {
        Err(e)
    }
}

#[cfg(target_os = "windows")]
pub fn process_start(pid: u32) -> std::io::Result<Option<u64>> {
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_INVALID_PARAMETER, FILETIME, GetLastError,
    };
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return if unsafe { GetLastError() } == ERROR_INVALID_PARAMETER {
            Ok(None)
        } else {
            Err(std::io::Error::last_os_error())
        };
    }
    let mut created = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let mut exit = created;
    let mut kernel = created;
    let mut user = created;
    let ok = unsafe { GetProcessTimes(handle, &mut created, &mut exit, &mut kernel, &mut user) };
    let err = std::io::Error::last_os_error();
    unsafe {
        CloseHandle(handle);
    }
    if ok == 0 {
        Err(err)
    } else {
        Ok(Some(
            (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime),
        ))
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
pub fn process_start(_pid: u32) -> std::io::Result<Option<u64>> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "process watching is unsupported",
    ))
}

fn fingerprint_opened(
    mut file: fs::File,
    metadata: fs::Metadata,
    allow_nonregular: bool,
) -> std::io::Result<Fingerprint> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mtime_ns = metadata
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos());
    if !metadata.is_file() {
        if !allow_nonregular {
            return Err(std::io::Error::other(
                "file_changed requires a regular file",
            ));
        }
        return Ok(Fingerprint {
            exists: true,
            len: metadata.len(),
            mtime_ns,
            sha256: String::new(),
            kind: Some("other".into()),
        });
    }
    let mut data = Vec::new();
    std::io::Read::by_ref(&mut file)
        .take(65536)
        .read_to_end(&mut data)?;
    Ok(Fingerprint {
        exists: true,
        len: metadata.len(),
        mtime_ns,
        sha256: format!("{:x}", Sha256::digest(&data)),
        kind: None,
    })
}

#[cfg(unix)]
fn open_nonblocking(path: &Path) -> std::io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
}

#[cfg(windows)]
fn open_nonblocking(path: &Path) -> std::io::Result<fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
}

#[cfg(not(any(unix, windows)))]
fn open_nonblocking(_path: &Path) -> std::io::Result<fs::File> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "file waits are unsupported",
    ))
}

#[cfg(target_os = "linux")]
fn opened_path(file: &fs::File) -> std::io::Result<std::path::PathBuf> {
    use std::os::fd::AsRawFd;
    fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))
}

#[cfg(target_os = "macos")]
fn opened_path(file: &fs::File) -> std::io::Result<std::path::PathBuf> {
    use std::os::{fd::AsRawFd, unix::ffi::OsStrExt};
    let mut bytes = [0u8; libc::MAXPATHLEN as usize];
    // SAFETY: F_GETPATH writes at most MAXPATHLEN bytes to the provided buffer.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, bytes.as_mut_ptr()) } == -1 {
        return Err(std::io::Error::last_os_error());
    }
    let end = bytes
        .iter()
        .position(|b| *b == 0)
        .ok_or_else(|| std::io::Error::other("unterminated descriptor path"))?;
    Ok(Path::new(std::ffi::OsStr::from_bytes(&bytes[..end])).to_path_buf())
}

#[cfg(windows)]
fn opened_path(file: &fs::File) -> std::io::Result<std::path::PathBuf> {
    use std::os::windows::{ffi::OsStringExt, io::AsRawHandle};
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFinalPathNameByHandleW(
            handle: *mut std::ffi::c_void,
            path: *mut u16,
            len: u32,
            flags: u32,
        ) -> u32;
    }
    let handle = file.as_raw_handle();
    // SAFETY: the valid file handle is held throughout both calls; a null buffer requests length.
    let needed = unsafe { GetFinalPathNameByHandleW(handle, std::ptr::null_mut(), 0, 0) };
    if needed == 0 || needed > 32768 {
        return Err(std::io::Error::last_os_error());
    }
    let mut buffer = vec![0u16; needed as usize];
    // SAFETY: buffer contains the reported number of writable UTF-16 code units.
    let written = unsafe { GetFinalPathNameByHandleW(handle, buffer.as_mut_ptr(), needed, 0) };
    if written == 0 || written >= needed {
        return Err(std::io::Error::last_os_error());
    }
    Ok(std::ffi::OsString::from_wide(&buffer[..written as usize]).into())
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn opened_path(_file: &fs::File) -> std::io::Result<std::path::PathBuf> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "file waits are unsupported",
    ))
}

fn checked_open(
    path: &Path,
    data_dir: &Path,
    home: &Path,
    captured: &[std::path::PathBuf],
) -> std::io::Result<fs::File> {
    let file = open_nonblocking(path)?;
    let actual = opened_path(&file)?;
    validate_opened_path(&actual, data_dir, home, captured)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::PermissionDenied, e))?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if file.metadata()?.file_attributes() & 0x400 != 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "reparse point refused",
            ));
        }
    }
    Ok(file)
}

#[cfg(all(test, unix))]
pub(crate) fn fingerprint(path: &Path) -> std::io::Result<Fingerprint> {
    let file = open_nonblocking(path)?;
    let metadata = file.metadata()?;
    fingerprint_opened(file, metadata, false)
}

pub struct FileObservation {
    pub exists: bool,
    pub fingerprint: Option<Fingerprint>,
}

pub fn observe_file(
    path: &Path,
    data_dir: &Path,
    home: &Path,
    changed: bool,
    polling: bool,
    hook: Option<fn(&Path)>,
    open_hook: Option<fn(&Path)>,
) -> std::io::Result<FileObservation> {
    let denied = |e| std::io::Error::new(std::io::ErrorKind::PermissionDenied, e);
    let captured = denied_roots(data_dir, home).map_err(denied)?;
    validate_file_path_with_home(path, data_dir, home).map_err(denied)?;
    if let Some(hook) = hook {
        hook(path);
    }
    let canonical = match fs::canonicalize(path) {
        Ok(path) => path,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            match fs::symlink_metadata(path) {
                Ok(_) => {
                    return Err(std::io::Error::other(
                        "path changed or is a dangling symlink",
                    ));
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
            let mut ancestor = path
                .parent()
                .ok_or_else(|| std::io::Error::other("missing parent"))?;
            let canonical_parent = loop {
                match fs::canonicalize(ancestor) {
                    Ok(parent) => break parent,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        ancestor = ancestor.parent().ok_or(e)?
                    }
                    Err(e) => return Err(e),
                }
            };
            let parent = checked_open(&canonical_parent, data_dir, home, &captured)?;
            if !parent.metadata()?.is_dir() {
                return Err(std::io::Error::other("ancestor is not a directory"));
            }
            match fs::symlink_metadata(path) {
                Ok(_) => return Err(std::io::Error::other("path changed during probe")),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
            return Ok(FileObservation {
                exists: false,
                fingerprint: changed.then(|| Fingerprint {
                    exists: false,
                    len: 0,
                    mtime_ns: None,
                    sha256: String::new(),
                    kind: None,
                }),
            });
        }
        Err(err) => return Err(err),
    };
    validate_file_path_with_home(&canonical, data_dir, home).map_err(denied)?;
    if let Some(hook) = open_hook {
        hook(&canonical);
    }
    let file = checked_open(&canonical, data_dir, home, &captured)?;
    let metadata = file.metadata()?;
    let fingerprint = if changed {
        Some(fingerprint_opened(file, metadata, polling)?)
    } else {
        None
    };
    Ok(FileObservation {
        exists: true,
        fingerprint,
    })
}
