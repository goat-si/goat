//! The host's soft open-file limit (RLIMIT_NOFILE): raised at start, checked by test fixtures.

/// The soft open-file limit (RLIMIT_NOFILE) the host raises itself to: macOS caps it at OPEN_MAX
/// (10240) or `kern.maxfilesperproc` if lower, Linux at 65536; never above the hard limit.
#[cfg(target_os = "macos")]
pub(super) fn open_file_cap() -> u64 {
    const OPEN_MAX: u64 = 10_240;
    let mut per_proc: libc::c_int = 0;
    let mut len = std::mem::size_of::<libc::c_int>();
    // SAFETY: reads one c_int sysctl into a local of exactly that size.
    let rc = unsafe {
        libc::sysctlbyname(
            c"kern.maxfilesperproc".as_ptr(),
            (&raw mut per_proc).cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    match u64::try_from(per_proc) {
        Ok(per_proc) if rc == 0 && per_proc > 0 => OPEN_MAX.min(per_proc),
        _ => OPEN_MAX,
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
pub(super) fn open_file_cap() -> u64 {
    65_536
}

/// The current (soft, hard) RLIMIT_NOFILE.
#[cfg(unix)]
pub(super) fn open_file_limits() -> std::io::Result<(u64, u64)> {
    let mut lim = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: getrlimit writes one rlimit into a local.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut lim) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok((lim.rlim_cur, lim.rlim_max))
}

/// Raises this process's soft open-file limit toward the hard limit, up to [open_file_cap], and
/// returns the soft limit (before, after). It never lowers the limit and a second call changes
/// nothing. The thread store keeps an append handle per thread it wrote to, so a host started
/// from Finder or an ssh shell (soft limit 256 on macOS) ran out of files after a few hundred
/// threads. A failure is logged and the host goes on with the limit it has.
/// Windows has no such per-process soft limit: it returns (u64::MAX, u64::MAX).
#[cfg(unix)]
pub fn raise_open_file_limit() -> (u64, u64) {
    let (soft, hard) = match open_file_limits() {
        Ok(limits) => limits,
        Err(error) => {
            tracing::warn!(target: "goat2_host::server", %error, "could not read the open file limit");
            return (0, 0);
        }
    };
    let want = hard.min(open_file_cap());
    if soft >= want {
        return (soft, soft);
    }
    let lim = libc::rlimit {
        rlim_cur: want,
        rlim_max: hard,
    };
    // SAFETY: setrlimit reads one rlimit from a local; only the soft limit changes.
    if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &lim) } != 0 {
        let error = std::io::Error::last_os_error();
        tracing::warn!(target: "goat2_host::server", %error, soft, want, "could not raise the open file limit");
        return (soft, soft);
    }
    (soft, open_file_limits().map_or(want, |(after, _)| after))
}

#[cfg(not(unix))]
pub fn raise_open_file_limit() -> (u64, u64) {
    (u64::MAX, u64::MAX)
}

/// Test fixtures that keep many threads' append handles open call this first: it raises the soft
/// limit like a host start and fails the test, naming the limits, when it stays below `need`.
#[cfg(test)]
pub(crate) fn require_open_files(need: u64) {
    let (before, after) = raise_open_file_limit();
    #[cfg(unix)]
    let hard = open_file_limits().map_or(0, |(_, hard)| hard);
    #[cfg(not(unix))]
    let hard = u64::MAX;
    assert!(
        after >= need,
        "this test needs {need} open files: the soft limit (RLIMIT_NOFILE) is {after} after raising \
         it from {before} toward the hard limit {hard}; raise the hard limit (ulimit -Hn) to run it"
    );
}
