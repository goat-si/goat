//! Returning freed heap to the operating system.
//!
//! glibc keeps memory a process freed in its malloc arenas (one per thread up to 8 x cores), so a
//! host that drops a large structure (the Bekko model, the usage ledger's events) shows the same RSS
//! as before. Measured on Linux (PERF-P0-01/02, docs/lanes/goat2_perf_host_memory.md): after the
//! Bekko session was dropped RSS stayed at 382 MB until `malloc_trim(0)` brought it to 67 MB.
//! macOS and Windows allocators return such memory by themselves, so this is a no-op there.

/// Hands free heap pages back to the OS after the caller dropped something large. Cheap enough
/// to call after each such release (it walks the arenas once); never call it on a hot path.
pub fn release_free_heap() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: malloc_trim only gives free pages back to the kernel; it never touches live memory.
    unsafe {
        libc::malloc_trim(0);
    }
}

/// Current process memory footprint in bytes for self-recycle thresholds:
/// - Linux: resident set size from `/proc/self/statm`.
/// - macOS: physical footprint (`ri_phys_footprint` via `proc_pid_rusage(RUSAGE_INFO_V2)`),
///   matching Activity Monitor / `vmmap` without counting freed-but-unreclaimed malloc pages.
/// - Other platforms: `None` (callers fall back to idle/age limits).
pub fn current_process_footprint_bytes() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let text = std::fs::read_to_string("/proc/self/statm").ok()?;
        let pages: u64 = text.split_whitespace().nth(1)?.parse().ok()?;
        // SAFETY: sysconf(_SC_PAGESIZE) is a pure query returning the OS page size.
        let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        let page_bytes = if page_size > 0 {
            page_size as u64
        } else {
            4096
        };
        Some(pages.saturating_mul(page_bytes))
    }
    #[cfg(target_os = "macos")]
    {
        let mut info = unsafe { std::mem::zeroed::<libc::rusage_info_v2>() };
        // SAFETY: proc_pid_rusage writes a `rusage_info_v2` struct into `info` when flavor is
        // `RUSAGE_INFO_V2`. `libc::rusage_info_t` is `*mut c_void`, so casting `&mut info` to
        // `*mut libc::rusage_info_t` passes the address of `info` directly as `<libproc.h>` expects.
        let rc = unsafe {
            libc::proc_pid_rusage(
                libc::getpid(),
                libc::RUSAGE_INFO_V2,
                (&raw mut info).cast::<libc::rusage_info_t>(),
            )
        };
        (rc == 0).then_some(info.ri_phys_footprint)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn release_free_heap_keeps_live_allocations_intact() {
        let live: Vec<Vec<u8>> = (0..64).map(|i| vec![i as u8; 64 * 1024]).collect();
        let freed: Vec<Vec<u8>> = (0..64).map(|_| vec![7u8; 64 * 1024]).collect();
        drop(freed);
        super::release_free_heap();
        assert!(
            live.iter()
                .enumerate()
                .all(|(i, v)| v.iter().all(|b| *b == i as u8))
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn current_process_footprint_bytes_reports_nonzero_memory() {
        let bytes = super::current_process_footprint_bytes();
        assert!(
            bytes.is_some_and(|b| b > 0),
            "expected positive process footprint, got {bytes:?}"
        );
    }
}
