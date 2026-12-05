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
}
