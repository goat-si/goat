//! FD-pinned Bubblewrap mount helpers (`--bind-fd` / `--ro-bind-fd`), ancestor `(dev, ino)`
//! swap verification, component-by-component `openat(..., O_NOFOLLOW)` pinning, and zero-spawn
//! `bwrap` binary capability probing.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::error::SandboxError;

/// Maximum bytes streamed when probing a trusted `bwrap` binary for `--bind-fd` / `--ro-bind-fd`.
const MAX_BWRAP_PROBE_BYTES: usize = 8 * 1024 * 1024;
/// Streaming chunk size (small so probing remains safe under strict `RLIMIT_AS`).
const PROBE_CHUNK_BYTES: usize = 64 * 1024;
/// Overlap retained across chunk boundaries (strictly larger than longest needle `b"--ro-bind-fd\0"`).
const PROBE_OVERLAP_BYTES: usize = 32;

/// Whether Bubblewrap mounts use FD-pinned `--bind-fd` / `--ro-bind-fd` or fall back to
/// path-based `--bind` / `--ro-bind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BwrapBindMode {
    /// Safe fallback when `bwrap` lacks `--bind-fd` / `--ro-bind-fd` support.
    #[default]
    PathFallback,
    /// FD-pinned mounts (`--bind-fd <fd> <dest>` / `--ro-bind-fd <fd> <dest>`) backed by
    /// `O_PATH | O_CLOEXEC | O_NOFOLLOW` component-walked descriptors and pre/post ancestor
    /// `(dev, ino)` verification.
    FdPinned,
}

/// POSIX `(dev, ino)` identity of one non-symlink ancestor segment along a mount path.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AncestorIdentity {
    pub path: PathBuf,
    pub dev: u64,
    pub ino: u64,
}

/// Capture the full non-symlink ancestor `(dev, ino)` chain from `/` down to `target` inclusive.
///
/// Fails closed if `target` is not an absolute Unix path, if any component cannot be `lstat`'d,
/// or if any component (including `target` itself) is a symlink.
#[cfg(unix)]
pub fn capture_ancestor_chain(target: &Path) -> Result<Vec<AncestorIdentity>, SandboxError> {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    let bytes = target.as_os_str().as_bytes();
    if bytes.is_empty() || bytes[0] != b'/' || bytes.contains(&0) {
        return Err(SandboxError::EnforcementFailed {
            stage: "linux_bwrap_fd_bind",
            detail: "pinned mount source must be a NUL-free absolute Unix path".to_string(),
        });
    }

    let mut chain = Vec::new();
    let mut prefix = Vec::with_capacity(bytes.len().max(1));

    // Always capture `/` first.
    let root_meta =
        std::fs::symlink_metadata(Path::new("/")).map_err(|source| SandboxError::Io {
            stage: "linux_bwrap_fd_bind_stat",
            source,
        })?;
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        return Err(SandboxError::EnforcementFailed {
            stage: "linux_bwrap_fd_bind",
            detail: "filesystem root `/` must be a non-symlink directory".to_string(),
        });
    }
    chain.push(AncestorIdentity {
        path: PathBuf::from("/"),
        dev: root_meta.dev(),
        ino: root_meta.ino(),
    });

    let segments: Vec<&[u8]> = bytes
        .split(|&b| b == b'/')
        .filter(|seg| !seg.is_empty())
        .collect();
    for (idx, seg) in segments.iter().enumerate() {
        if *seg == b"." || *seg == b".." {
            return Err(SandboxError::EnforcementFailed {
                stage: "linux_bwrap_fd_bind",
                detail: "pinned mount source must be lexically normalized (no `.` or `..`)"
                    .to_string(),
            });
        }
        prefix.push(b'/');
        prefix.extend_from_slice(seg);
        let cur_path = PathBuf::from(OsStr::from_bytes(&prefix));
        let meta = std::fs::symlink_metadata(&cur_path).map_err(|source| SandboxError::Io {
            stage: "linux_bwrap_fd_bind_stat",
            source,
        })?;
        if meta.file_type().is_symlink() {
            return Err(SandboxError::EnforcementFailed {
                stage: "linux_bwrap_fd_bind",
                detail: format!("symlink detected in pinned mount ancestor chain at {cur_path:?}"),
            });
        }
        let is_last = idx + 1 == segments.len();
        if !is_last && !meta.is_dir() {
            return Err(SandboxError::EnforcementFailed {
                stage: "linux_bwrap_fd_bind",
                detail: format!("non-directory ancestor detected in mount chain at {cur_path:?}"),
            });
        }
        chain.push(AncestorIdentity {
            path: cur_path,
            dev: meta.dev(),
            ino: meta.ino(),
        });
    }

    Ok(chain)
}

#[cfg(not(unix))]
pub fn capture_ancestor_chain(target: &Path) -> Result<Vec<AncestorIdentity>, SandboxError> {
    let _ = target;
    Err(SandboxError::PlatformUnsupported(
        "Linux bwrap ancestor (dev, ino) verification requires Unix metadata",
    ))
}

/// Re-verify that every path in `expected` is still a non-symlink with its exact `(dev, ino)`.
#[cfg(unix)]
pub fn verify_ancestor_chain(expected: &[AncestorIdentity]) -> Result<(), SandboxError> {
    use std::os::unix::fs::MetadataExt;

    if expected.is_empty() {
        return Err(SandboxError::EnforcementFailed {
            stage: "linux_bwrap_fd_bind",
            detail: "ancestor identity chain must not be empty".to_string(),
        });
    }
    for (idx, entry) in expected.iter().enumerate() {
        let meta = std::fs::symlink_metadata(&entry.path).map_err(|source| SandboxError::Io {
            stage: "linux_bwrap_fd_bind_verify",
            source,
        })?;
        if meta.file_type().is_symlink() {
            return Err(SandboxError::EnforcementFailed {
                stage: "linux_bwrap_fd_bind",
                detail: format!("ancestor {:?} was replaced by a symlink", entry.path),
            });
        }
        let is_last = idx + 1 == expected.len();
        if !is_last && !meta.is_dir() {
            return Err(SandboxError::EnforcementFailed {
                stage: "linux_bwrap_fd_bind",
                detail: format!("ancestor {:?} is no longer a directory", entry.path),
            });
        }
        if meta.dev() != entry.dev || meta.ino() != entry.ino {
            return Err(SandboxError::EnforcementFailed {
                stage: "linux_bwrap_fd_bind",
                detail: format!(
                    "ancestor {:?} identity swap detected: expected (dev={}, ino={}), got (dev={}, ino={})",
                    entry.path,
                    entry.dev,
                    entry.ino,
                    meta.dev(),
                    meta.ino()
                ),
            });
        }
    }
    Ok(())
}

#[cfg(not(unix))]
pub fn verify_ancestor_chain(expected: &[AncestorIdentity]) -> Result<(), SandboxError> {
    let _ = expected;
    Err(SandboxError::PlatformUnsupported(
        "Linux bwrap ancestor (dev, ino) verification requires Unix metadata",
    ))
}

/// Open a pinned file descriptor to `target` using component-by-component `openat(..., O_NOFOLLOW)`
/// from `/` with pre-open and post-open ancestor `(dev, ino)` swap verification and `fstat`
/// verification at every hop.
///
/// On Linux this uses `O_PATH | O_CLOEXEC | O_NOFOLLOW` (which safely pins directories, files,
/// and Unix domain sockets without triggering open side effects, and verifies
/// `/proc/self/fd/<fd>` matches `target`). On non-Linux Unix it falls back to
/// `O_RDONLY | O_CLOEXEC | O_NOFOLLOW` so unit tests can exercise the component walk.
///
/// The caller owns the returned raw descriptor (`FD_CLOEXEC` is set) and must close it.
#[cfg(unix)]
pub fn open_pinned_mount_fd(target: &Path) -> Result<(i32, Vec<AncestorIdentity>), SandboxError> {
    use std::ffi::CString;
    use std::io;
    use std::os::unix::ffi::OsStrExt;

    // 1. Pre-open snapshot of every ancestor `(dev, ino)` (fails closed on any symlink).
    let before = capture_ancestor_chain(target)?;

    #[cfg(target_os = "linux")]
    let leaf_flags: libc::c_int = libc::O_PATH | libc::O_CLOEXEC | libc::O_NOFOLLOW;
    #[cfg(not(target_os = "linux"))]
    let leaf_flags: libc::c_int = libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW;

    #[cfg(target_os = "linux")]
    let dir_flags: libc::c_int =
        libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW;
    #[cfg(not(target_os = "linux"))]
    let dir_flags: libc::c_int =
        libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW;

    let root_c = CString::new("/").map_err(|_| SandboxError::EnforcementFailed {
        stage: "linux_bwrap_fd_bind",
        detail: "failed to construct root path".to_string(),
    })?;
    // SAFETY: static valid NUL-terminated path with safe open flags.
    let mut cur_fd = unsafe { libc::open(root_c.as_ptr(), dir_flags) };
    if cur_fd < 0 {
        return Err(SandboxError::Io {
            stage: "linux_bwrap_fd_bind_open",
            source: io::Error::last_os_error(),
        });
    }

    let verify_fd_matches = |fd: i32, expected: &AncestorIdentity| -> Result<(), SandboxError> {
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstat(fd, &mut st) } != 0 {
            return Err(SandboxError::Io {
                stage: "linux_bwrap_fd_bind_fstat",
                source: io::Error::last_os_error(),
            });
        }
        if (st.st_mode & libc::S_IFMT) == libc::S_IFLNK {
            return Err(SandboxError::EnforcementFailed {
                stage: "linux_bwrap_fd_bind",
                detail: format!(
                    "opened descriptor for {:?} resolved to a symlink",
                    expected.path
                ),
            });
        }
        let actual_dev = st.st_dev as u64;
        let actual_ino = st.st_ino as u64;
        if actual_dev != expected.dev || actual_ino != expected.ino {
            return Err(SandboxError::EnforcementFailed {
                stage: "linux_bwrap_fd_bind",
                detail: format!(
                    "opened descriptor for {:?} inode mismatch: expected (dev={}, ino={}), got (dev={}, ino={})",
                    expected.path, expected.dev, expected.ino, actual_dev, actual_ino
                ),
            });
        }
        Ok(())
    };

    if let Err(err) = verify_fd_matches(cur_fd, &before[0]) {
        unsafe { libc::close(cur_fd) };
        return Err(err);
    }

    // 2. Walk every segment strictly via `openat(cur_fd, segment, ... | O_NOFOLLOW)` so an
    //    intermediate ancestor cannot be swapped to a symlink mid-walk.
    let bytes = target.as_os_str().as_bytes();
    let segments: Vec<&[u8]> = bytes
        .split(|&b| b == b'/')
        .filter(|seg| !seg.is_empty())
        .collect();
    for (idx, seg) in segments.iter().enumerate() {
        let seg_c = CString::new(*seg).map_err(|_| {
            unsafe { libc::close(cur_fd) };
            SandboxError::EnforcementFailed {
                stage: "linux_bwrap_fd_bind",
                detail: "mount path segment contains forbidden NUL byte".to_string(),
            }
        })?;
        let is_last = idx + 1 == segments.len();
        let flags = if is_last { leaf_flags } else { dir_flags };
        // SAFETY: `cur_fd` is a valid open directory fd and `seg_c` is NUL-terminated.
        let next_fd = unsafe { libc::openat(cur_fd, seg_c.as_ptr(), flags) };
        let open_err = io::Error::last_os_error();
        unsafe { libc::close(cur_fd) };
        if next_fd < 0 {
            return Err(if open_err.raw_os_error() == Some(libc::ELOOP) {
                SandboxError::EnforcementFailed {
                    stage: "linux_bwrap_fd_bind",
                    detail: format!(
                        "symlink swap blocked by O_NOFOLLOW while opening {:?}",
                        before[idx + 1].path
                    ),
                }
            } else {
                SandboxError::Io {
                    stage: "linux_bwrap_fd_bind_openat",
                    source: open_err,
                }
            });
        }
        cur_fd = next_fd;
        if let Err(err) = verify_fd_matches(cur_fd, &before[idx + 1]) {
            unsafe { libc::close(cur_fd) };
            return Err(err);
        }
    }

    // 3. On Linux, confirm `/proc/self/fd/<cur_fd>` resolves to the exact canonical target bytes.
    #[cfg(target_os = "linux")]
    {
        let proc_link = PathBuf::from(format!("/proc/self/fd/{cur_fd}"));
        match std::fs::read_link(&proc_link) {
            Ok(resolved) => {
                let norm_resolved = crate::unix_paths::normalize_lexical_unix_bytes(
                    resolved.as_os_str().as_bytes(),
                );
                let norm_target = crate::unix_paths::normalize_lexical_unix_bytes(bytes);
                if norm_resolved != norm_target {
                    unsafe { libc::close(cur_fd) };
                    return Err(SandboxError::EnforcementFailed {
                        stage: "linux_bwrap_fd_bind",
                        detail:
                            "opened mount fd `/proc/self/fd` target drifted from canonical path"
                                .to_string(),
                    });
                }
            }
            Err(source) => {
                unsafe { libc::close(cur_fd) };
                return Err(SandboxError::Io {
                    stage: "linux_bwrap_fd_bind_proc_readlink",
                    source,
                });
            }
        }
    }

    // 4. Post-open verification of the entire ancestor `(dev, ino)` chain.
    if let Err(err) = verify_ancestor_chain(&before) {
        unsafe { libc::close(cur_fd) };
        return Err(err);
    }

    Ok((cur_fd, before))
}

fn is_option_delimiter_before(b: u8) -> bool {
    matches!(b, 0 | b' ' | b'\t' | b'\n' | b'\r' | b'"' | b'\'')
}

fn is_option_delimiter_after(b: u8) -> bool {
    matches!(b, 0 | b' ' | b'\t' | b'\n' | b'\r' | b'"' | b'\'' | b'=')
}

fn contains_option_token(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    let mut start = 0usize;
    while start + needle.len() <= haystack.len() {
        let Some(rel) = haystack[start..]
            .windows(needle.len())
            .position(|w| w == needle)
        else {
            return false;
        };
        let pos = start + rel;
        let ok_before = pos == 0 || is_option_delimiter_before(haystack[pos - 1]);
        let after = pos + needle.len();
        let ok_after = after == haystack.len() || is_option_delimiter_after(haystack[after]);
        if ok_before && ok_after {
            return true;
        }
        start = pos + 1;
    }
    false
}

/// Pure check over `bwrap` binary bytes (`.rodata` static option strings) for `--bind-fd` and
/// `--ro-bind-fd` support.
pub fn bwrap_binary_supports_bind_fd(bytes: &[u8]) -> bool {
    contains_option_token(bytes, b"--bind-fd") && contains_option_token(bytes, b"--ro-bind-fd")
}

/// Pure check over `bwrap --help` text for `--bind-fd` and `--ro-bind-fd` support.
pub fn bwrap_help_supports_bind_fd(help: &str) -> bool {
    bwrap_binary_supports_bind_fd(help.as_bytes())
}

/// Zero-spawn probe checking whether the trusted `bwrap` binary supports `--bind-fd` and
/// `--ro-bind-fd`.
///
/// Streams the binary in small 64 KiB chunks (capped at 8 MiB) so it remains safe under strict
/// `RLIMIT_AS` and never spawns a child process. Unreadable/execute-only setuid binaries (e.g.
/// `4711`, returning `EACCES`) or non-regular files degrade cleanly to `false` (safe fallback to
/// `--bind` / `--ro-bind`).
pub fn probe_bwrap_bind_fd_support(bwrap_bin: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(bwrap_bin) else {
        return false;
    };
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_BWRAP_PROBE_BYTES as u64 {
        return false;
    }
    let Ok(mut file) = File::open(bwrap_bin) else {
        return false;
    };

    let mut found_bind_fd = false;
    let mut found_ro_bind_fd = false;
    let mut total_read = 0usize;
    let mut buf = vec![0u8; PROBE_OVERLAP_BYTES + PROBE_CHUNK_BYTES];
    let mut carry = 0usize;

    while total_read < MAX_BWRAP_PROBE_BYTES {
        let to_read = PROBE_CHUNK_BYTES.min(MAX_BWRAP_PROBE_BYTES - total_read);
        let n = match file.read(&mut buf[carry..carry + to_read]) {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => return false,
        };
        total_read += n;
        let window_len = carry + n;
        let window = &buf[..window_len];
        if !found_bind_fd && contains_option_token(window, b"--bind-fd") {
            found_bind_fd = true;
        }
        if !found_ro_bind_fd && contains_option_token(window, b"--ro-bind-fd") {
            found_ro_bind_fd = true;
        }
        if found_bind_fd && found_ro_bind_fd {
            return true;
        }
        let next_carry = window_len.min(PROBE_OVERLAP_BYTES);
        let src_start = window_len - next_carry;
        buf.copy_within(src_start..window_len, 0);
        carry = next_carry;
    }

    found_bind_fd && found_ro_bind_fd
}
