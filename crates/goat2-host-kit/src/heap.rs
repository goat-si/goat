//! Returning freed heap to the operating system and reading process memory footprint.
//!
//! - Linux/glibc keeps freed memory in per-thread malloc arenas until `malloc_trim(0)` returns it.
//! - Windows coalesces free blocks on the default process heap via `HeapCompact(GetProcessHeap(), 0)`
//!   without touching private heaps or faulting live working-set pages; `K32GetProcessMemoryInfo`
//!   (`PrivateUsage`) reports private committed bytes for self-recycle thresholds.
//! - macOS returns freed heap pages automatically and reports `ri_phys_footprint`.

/// Hands free heap pages back to the OS after the caller dropped something large. Cheap enough
/// to call after each such release (it walks the arenas once); never call it on a hot path.
pub fn release_free_heap() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: malloc_trim only gives free pages back to the kernel; it never touches live memory.
    unsafe {
        libc::malloc_trim(0);
    }
    #[cfg(windows)]
    windows_impl::compact_process_heaps();
}

/// Current process memory footprint in bytes for self-recycle thresholds:
/// - Linux: resident set size from `/proc/self/statm`.
/// - macOS: physical footprint (`ri_phys_footprint` via `proc_pid_rusage(RUSAGE_INFO_V2)`),
///   matching Activity Monitor / `vmmap` without counting freed-but-unreclaimed malloc pages.
/// - Windows: private committed bytes (`PrivateUsage` via `K32GetProcessMemoryInfo`, falling back
///   to `WorkingSetSize` if zero), matching Task Manager commit charge.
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
    #[cfg(windows)]
    {
        windows_impl::process_footprint_bytes()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        None
    }
}

#[cfg(windows)]
mod windows_impl {
    use std::ffi::c_void;

    #[repr(C)]
    struct ProcessMemoryCountersEx {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
        private_usage: usize,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn GetProcessHeap() -> *mut c_void;
        fn HeapCompact(h_heap: *mut c_void, dw_flags: u32) -> usize;
        fn K32GetProcessMemoryInfo(
            process: *mut c_void,
            ppsmem_counters: *mut ProcessMemoryCountersEx,
            cb: u32,
        ) -> i32;
    }

    pub(super) fn compact_process_heaps() {
        // Compact only the default process heap (private heaps from GetProcessHeaps are unpinned).
        // SAFETY: GetProcessHeap returns the process's default heap; HeapCompact locks internally.
        let default = unsafe { GetProcessHeap() };
        if !default.is_null() {
            unsafe {
                let _ = HeapCompact(default, 0);
            }
        }
    }

    pub(super) fn process_footprint_bytes() -> Option<u64> {
        let mut counters: ProcessMemoryCountersEx = unsafe { std::mem::zeroed() };
        counters.cb = std::mem::size_of::<ProcessMemoryCountersEx>() as u32;
        // SAFETY: `GetCurrentProcess()` is a valid pseudo-handle and `counters.cb` matches the struct size.
        let ok =
            unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) };
        if ok == 0 {
            return None;
        }
        let bytes = if counters.private_usage > 0 {
            counters.private_usage
        } else {
            counters.working_set_size
        };
        (bytes > 0).then_some(bytes as u64)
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

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn current_process_footprint_bytes_reports_nonzero_memory() {
        let bytes = super::current_process_footprint_bytes();
        assert!(
            bytes.is_some_and(|b| b > 0),
            "expected positive process footprint, got {bytes:?}"
        );
    }
}
