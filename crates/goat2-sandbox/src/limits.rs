//! Unix resource limits, descriptor hygiene, policy-fd ingestion, and
//! process-environment clearing.

#[cfg(unix)]
use std::fs::File;
#[cfg(unix)]
use std::io::{self, Read};
#[cfg(unix)]
use std::os::fd::{FromRawFd, OwnedFd};

#[cfg(unix)]
use crate::error::SandboxError;
#[cfg(unix)]
use crate::policy::{MAX_POLICY_BYTES, ResourceLimits, SandboxPolicy};

#[cfg(target_os = "linux")]
type RlimitResource = libc::__rlimit_resource_t;
#[cfg(all(unix, not(target_os = "linux")))]
type RlimitResource = libc::c_int;

#[cfg(unix)]
fn set_rlimit_capped(
    stage: &'static str,
    resource: RlimitResource,
    value: u64,
) -> Result<(), SandboxError> {
    let mut current = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    if unsafe { libc::getrlimit(resource, &mut current) } != 0 {
        return Err(SandboxError::Io {
            stage,
            source: io::Error::last_os_error(),
        });
    }

    // Never raise an inherited hard limit; clamp soft <= hard.
    let target = libc::rlim_t::try_from(value).unwrap_or(libc::RLIM_INFINITY);
    let hard = current.rlim_max.min(target);
    let next = libc::rlimit {
        rlim_cur: current.rlim_cur.min(hard),
        rlim_max: hard,
    };
    if unsafe { libc::setrlimit(resource, &next) } != 0 {
        return Err(SandboxError::Io {
            stage,
            source: io::Error::last_os_error(),
        });
    }
    Ok(())
}

/// Apply configured POSIX resource limits to the current process without ever
/// raising an inherited hard limit.
#[cfg(unix)]
pub fn apply_rlimits(limits: &ResourceLimits) -> Result<(), SandboxError> {
    apply_rlimits_but_open_files(limits)?;
    apply_open_files_limit(limits)
}

/// The limit on open files alone. The launcher sets it last, so its own checks never run out of descriptors.
#[cfg(unix)]
pub fn apply_open_files_limit(limits: &ResourceLimits) -> Result<(), SandboxError> {
    if let Some(nofile) = limits.max_open_files {
        set_rlimit_capped("rlimit_nofile", libc::RLIMIT_NOFILE, nofile)?;
    }
    Ok(())
}

/// Every limit except the one on open files.
#[cfg(unix)]
pub fn apply_rlimits_but_open_files(limits: &ResourceLimits) -> Result<(), SandboxError> {
    if limits.disable_core_dumps {
        set_rlimit_capped("rlimit_core", libc::RLIMIT_CORE, 0)?;
    }
    if let Some(cpu) = limits.max_cpu_seconds {
        set_rlimit_capped("rlimit_cpu", libc::RLIMIT_CPU, cpu)?;
    }
    if let Some(nproc) = limits.max_processes {
        set_rlimit_capped("rlimit_nproc", libc::RLIMIT_NPROC, nproc)?;
    }
    if let Some(fsize) = limits.max_file_size_bytes {
        set_rlimit_capped("rlimit_fsize", libc::RLIMIT_FSIZE, fsize)?;
    }
    #[cfg(target_os = "linux")]
    if let Some(as_bytes) = limits.max_memory_bytes {
        set_rlimit_capped("rlimit_as", libc::RLIMIT_AS, as_bytes)?;
    }
    Ok(())
}

/// Close every open file descriptor `>= 3` except `keep_fd` (if specified).
#[cfg(unix)]
pub fn close_extra_fds(keep_fd: Option<i32>) -> Result<(), SandboxError> {
    close_fds_except(keep_fd.as_slice())
}

/// Close every open file descriptor `>= 3` except those in `keep`.
#[cfg(target_os = "macos")]
pub(crate) fn close_fds_except(keep: &[i32]) -> Result<(), SandboxError> {
    let pid = unsafe { libc::getpid() };
    let needed =
        unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0) };
    if needed <= 0 {
        return Err(SandboxError::Io {
            stage: "close_extra_fds_size",
            source: io::Error::last_os_error(),
        });
    }

    let entry_size = std::mem::size_of::<libc::proc_fdinfo>();
    let count = (needed as usize / entry_size) + 64;
    let mut fds: Vec<libc::proc_fdinfo> = Vec::with_capacity(count);
    let buf_bytes =
        i32::try_from(count * entry_size).map_err(|_| SandboxError::EnforcementFailed {
            stage: "close_extra_fds",
            detail: "descriptor list buffer size overflow".to_string(),
        })?;

    let read = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDLISTFDS,
            0,
            fds.as_mut_ptr().cast(),
            buf_bytes,
        )
    };
    if read <= 0 || read >= buf_bytes || !(read as usize).is_multiple_of(entry_size) {
        return Err(SandboxError::EnforcementFailed {
            stage: "close_extra_fds",
            detail: "cannot enumerate all inherited file descriptors".to_string(),
        });
    }
    unsafe { fds.set_len(read as usize / entry_size) };

    for entry in fds {
        let fd = entry.proc_fd;
        if fd < 3 || keep.contains(&fd) {
            continue;
        }
        if unsafe { libc::close(fd) } != 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() != Some(libc::EBADF) {
                return Err(SandboxError::Io {
                    stage: "close_extra_fds",
                    source: err,
                });
            }
        }
    }
    Ok(())
}

/// Close every open file descriptor `>= 3` except those in `keep`.
#[cfg(target_os = "linux")]
pub(crate) fn close_fds_except(keep: &[i32]) -> Result<(), SandboxError> {
    fn close_range_span(first: u32, last: u32) -> io::Result<()> {
        if first > last {
            return Ok(());
        }
        if unsafe { libc::syscall(libc::SYS_close_range, first, last, 0u32) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    let mut kept: Vec<u32> = keep
        .iter()
        .filter_map(|fd| u32::try_from(*fd).ok())
        .filter(|fd| *fd >= 3)
        .collect();
    kept.sort_unstable();
    // The gaps between the kept ones. A descriptor is an i32, so adding one never overflows.
    let mut next = 3;
    let mut result = Ok(());
    for fd in kept {
        if fd > next {
            result = result.and_then(|()| close_range_span(next, fd - 1));
        }
        next = fd + 1;
    }
    let result = result.and_then(|()| close_range_span(next, u32::MAX));

    match result {
        Ok(()) => Ok(()),
        Err(err) if err.raw_os_error() == Some(libc::ENOSYS) => close_fds_procfs(keep),
        Err(source) => Err(SandboxError::Io {
            stage: "close_extra_fds",
            source,
        }),
    }
}

#[cfg(target_os = "linux")]
fn close_fds_procfs(keep: &[i32]) -> Result<(), SandboxError> {
    let entries = std::fs::read_dir("/proc/self/fd").map_err(|source| SandboxError::Io {
        stage: "close_extra_fds_procfs",
        source,
    })?;
    let mut to_close = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|source| SandboxError::Io {
            stage: "close_extra_fds_procfs",
            source,
        })?;
        if let Some(name) = entry.file_name().to_str()
            && let Ok(fd) = name.parse::<i32>()
            && fd >= 3
            && !keep.contains(&fd)
        {
            to_close.push(fd);
        }
    }
    // Close after dropping the directory iterator so the directory fd itself is closed cleanly.
    for fd in to_close {
        if unsafe { libc::close(fd) } != 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() != Some(libc::EBADF) {
                return Err(SandboxError::Io {
                    stage: "close_extra_fds_procfs",
                    source: err,
                });
            }
        }
    }
    Ok(())
}

#[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
pub(crate) fn close_fds_except(keep: &[i32]) -> Result<(), SandboxError> {
    let mut current = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    let max_fd: i32 = if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut current) } == 0 {
        i32::try_from(current.rlim_cur).unwrap_or(4096).min(65536)
    } else {
        4096
    };
    for fd in 3..max_fd {
        if keep.contains(&fd) {
            continue;
        }
        let _ = unsafe { libc::close(fd) };
    }
    Ok(())
}

/// Read, bound-check, parse, and validate a [`SandboxPolicy`] from an inherited
/// file descriptor `fd >= 3`, closing `fd` unconditionally before returning.
#[cfg(unix)]
pub fn read_policy_from_fd(fd: i32) -> Result<SandboxPolicy, SandboxError> {
    SandboxPolicy::from_json_slice(&read_policy_bytes_from_fd(fd)?)
}

/// Read at most one byte more than [`MAX_POLICY_BYTES`] from an inherited file descriptor `fd >= 3`,
/// closing `fd` unconditionally before returning. The parser refuses the oversized result.
#[cfg(unix)]
pub fn read_policy_bytes_from_fd(fd: i32) -> Result<Vec<u8>, SandboxError> {
    if fd < 3 {
        return Err(SandboxError::InvalidPolicyFd(fd));
    }

    // Confirm the descriptor is open before taking ownership via OwnedFd.
    if unsafe { libc::fcntl(fd, libc::F_GETFD) } == -1 {
        return Err(SandboxError::InvalidPolicyFd(fd));
    }

    let owned = unsafe { OwnedFd::from_raw_fd(fd) };
    let file = File::from(owned);

    // Read at explicit offsets from 0 where the descriptor allows it: another process holding the
    // same open file (goat2-host passes a read-only copy by number) cannot move this read's offset.
    // A pipe or socket cannot seek (ESPIPE) and is read from where it is.
    let mut buf = vec![0u8; MAX_POLICY_BYTES + 1];
    let mut len = 0;
    let mut positioned = true;
    while len < buf.len() {
        let read = if positioned {
            std::os::unix::fs::FileExt::read_at(&file, &mut buf[len..], len as u64)
        } else {
            (&file).read(&mut buf[len..])
        };
        match read {
            Ok(0) => break,
            Ok(n) => len += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) if positioned && len == 0 && e.raw_os_error() == Some(libc::ESPIPE) => {
                positioned = false;
            }
            // goat2-host's carrier off Linux is a POSIX shared-memory object: XNU fails pread with
            // ESPIPE (not a vnode) and read with ENXIO (`fo_no_read`), so map it instead.
            Err(source) if len == 0 => match read_mapped_policy(&file) {
                Ok(mapped) => {
                    buf = mapped;
                    len = buf.len();
                    break;
                }
                Err(too_large @ SandboxError::PolicyTooLarge { .. }) => return Err(too_large),
                Err(_) => {
                    return Err(SandboxError::Io {
                        stage: "read_policy_fd",
                        source,
                    });
                }
            },
            Err(source) => {
                return Err(SandboxError::Io {
                    stage: "read_policy_fd",
                    source,
                });
            }
        }
    }
    buf.truncate(len);
    // Close the policy descriptor immediately before validation/further setup.
    drop(file);

    Ok(buf)
}

/// The policy in a descriptor that can only be mapped (a macOS POSIX shared-memory object): its
/// size is rounded up to a page with zero bytes, which JSON text never contains, so they are cut.
/// An object larger than [MAX_POLICY_BYTES] rounded up to a page is refused whatever it holds.
#[cfg(unix)]
fn read_mapped_policy(file: &File) -> Result<Vec<u8>, SandboxError> {
    use std::os::fd::AsRawFd;
    let io_error = |source| SandboxError::Io {
        stage: "map_policy_fd",
        source,
    };
    let size = file.metadata().map_err(io_error)?.len();
    if size == 0 {
        return Err(io_error(io::Error::other("an empty policy object")));
    }
    // SAFETY: plain sysconf query.
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(1) as u64;
    let limit = (MAX_POLICY_BYTES as u64).div_ceil(page) * page;
    if size > limit {
        return Err(SandboxError::PolicyTooLarge {
            limit: MAX_POLICY_BYTES,
            actual: usize::try_from(size).unwrap_or(usize::MAX),
        });
    }
    let len = size as usize;
    // SAFETY: maps the object's `len` bytes (at most one page over MAX_POLICY_BYTES) of a live
    // descriptor read-only, copies them and unmaps; the mapping is not used after munmap.
    let mut bytes = unsafe {
        let map = libc::mmap(
            std::ptr::null_mut(),
            len,
            libc::PROT_READ,
            libc::MAP_SHARED,
            file.as_raw_fd(),
            0,
        );
        if map == libc::MAP_FAILED {
            return Err(io_error(io::Error::last_os_error()));
        }
        let bytes = std::slice::from_raw_parts(map.cast::<u8>(), len).to_vec();
        libc::munmap(map, len);
        bytes
    };
    while bytes.last() == Some(&0) {
        bytes.pop();
    }
    Ok(bytes)
}

/// Clear the current process environment table in place.
///
/// Must only be called in a single-threaded launcher process before `exec`.
#[cfg(target_os = "linux")]
pub fn clear_process_environment() -> Result<(), SandboxError> {
    if unsafe { libc::clearenv() } != 0 {
        return Err(SandboxError::Io {
            stage: "clear_environment",
            source: io::Error::last_os_error(),
        });
    }
    Ok(())
}

/// Clear the current process environment table in place.
///
/// Must only be called in a single-threaded launcher process before `exec`.
#[cfg(target_os = "macos")]
pub fn clear_process_environment() -> Result<(), SandboxError> {
    unsafe extern "C" {
        fn _NSGetEnviron() -> *mut *mut *mut libc::c_char;
    }
    static mut EMPTY_ENV: [*mut libc::c_char; 1] = [std::ptr::null_mut()];
    let environ = unsafe { _NSGetEnviron() };
    if environ.is_null() {
        return Err(SandboxError::EnforcementFailed {
            stage: "clear_environment",
            detail: "cannot access process environment pointer".to_string(),
        });
    }
    unsafe { *environ = std::ptr::addr_of_mut!(EMPTY_ENV).cast() };
    Ok(())
}

#[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
pub fn clear_process_environment() -> Result<(), SandboxError> {
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use std::io::Write;
    use std::os::fd::IntoRawFd;

    use super::*;

    /// `fd` moved to a high number (one slot of 20 per test, below the soft descriptor limit,
    /// which is 256 in a default macOS shell), so a descriptor another test opens meanwhile (the
    /// lowest free number) never takes it while this test checks or closes it by number.
    fn high_fd(fd: i32, slot: i32) -> i32 {
        let mut limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        assert_eq!(
            unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) },
            0
        );
        let soft = i32::try_from(limit.rlim_cur).unwrap_or(i32::MAX);
        let floor = 900.min(soft.saturating_sub(64)) + slot * 20;
        let high = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, floor) };
        assert!(
            (floor..floor + 20).contains(&high),
            "{high}: {}",
            io::Error::last_os_error()
        );
        unsafe { libc::close(fd) };
        high
    }

    #[test]
    fn read_policy_from_fd_rejects_stdio_and_closed_fds() {
        for fd in [-1, 0, 1, 2] {
            assert!(matches!(
                read_policy_from_fd(fd),
                Err(SandboxError::InvalidPolicyFd(actual)) if actual == fd
            ));
        }

        // Open a pipe, close read end, confirm InvalidPolicyFd.
        let mut fds = [0i32; 2];
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        let read_fd = high_fd(fds[0], 0);
        unsafe {
            libc::close(read_fd);
            libc::close(fds[1]);
        }
        assert!(matches!(
            read_policy_from_fd(read_fd),
            Err(SandboxError::InvalidPolicyFd(_))
        ));
    }

    #[test]
    fn read_policy_from_fd_reads_valid_policy_and_closes_fd() {
        let mut fds = [0i32; 2];
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        let read_fd = high_fd(fds[0], 1);
        let mut writer = unsafe { File::from_raw_fd(fds[1]) };
        let payload = serde_json::to_vec(&SandboxPolicy::default()).unwrap();
        writer.write_all(&payload).unwrap();
        drop(writer);

        let policy = read_policy_from_fd(read_fd).unwrap();
        assert_eq!(policy, SandboxPolicy::default());

        // Descriptor must already be closed.
        assert_eq!(unsafe { libc::fcntl(read_fd, libc::F_GETFD) }, -1);
    }

    /// The mapped form (goat2-host's shm object off Linux): the policy followed by zero bytes
    /// parses, cut at the padding, up to MAX_POLICY_BYTES rounded up to a page; one byte more is
    /// refused as too large even when it holds a short policy and zeros.
    #[test]
    fn read_mapped_policy_cuts_the_zero_page_padding() {
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as u64;
        let limit = (MAX_POLICY_BYTES as u64).div_ceil(page) * page;
        let json = serde_json::to_vec(&SandboxPolicy::default()).unwrap();
        let mut largest = json.clone();
        largest.resize(MAX_POLICY_BYTES, b' ');
        for (payload, size) in [
            (json.clone(), json.len() as u64 + 4096),
            (largest.clone(), limit),
        ] {
            let mut file = tempfile::tempfile().unwrap();
            file.write_all(&payload).unwrap();
            file.set_len(size).unwrap();
            let bytes = read_mapped_policy(&file).unwrap();
            assert_eq!(bytes, payload);
            assert_eq!(
                SandboxPolicy::from_json_slice(&bytes).unwrap(),
                SandboxPolicy::default()
            );
        }
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(&json).unwrap();
        file.set_len(limit + 1).unwrap();
        assert!(matches!(
            read_mapped_policy(&file),
            Err(SandboxError::PolicyTooLarge { .. })
        ));
    }

    #[test]
    fn read_policy_from_fd_rejects_oversized_and_closes_fd() {
        let tmp = tempfile::tempfile().unwrap();
        let mut writer = tmp.try_clone().unwrap();
        let oversized = vec![b' '; MAX_POLICY_BYTES + 16];
        writer.write_all(&oversized).unwrap();
        drop(writer);

        // Rewind to start before reading.
        use std::io::Seek;
        let mut reader = tmp;
        reader.rewind().unwrap();
        let raw_fd = high_fd(reader.into_raw_fd(), 2);

        let err = read_policy_from_fd(raw_fd).unwrap_err();
        assert!(matches!(err, SandboxError::PolicyTooLarge { .. }));
        assert_eq!(unsafe { libc::fcntl(raw_fd, libc::F_GETFD) }, -1);
    }
}
