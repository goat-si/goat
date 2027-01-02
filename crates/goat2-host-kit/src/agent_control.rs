//! Global agent pause state and hardware-aware soft concurrency sizing.
//!
//! Complements the per-parent 32 hard child cap (`HARD_CONCURRENCY_CAP`) with a RAM/CPU-aware
//! soft concurrency limit and an explicit override.

/// Hard upper bound on concurrent agent work (matches `DEFAULT_MAX_CHILDREN_PER_PARENT`).
pub const HARD_CONCURRENCY_CAP: usize = 32;

/// One gibibyte in bytes.
pub const GIB_BYTES: u64 = 1024 * 1024 * 1024;

/// RAM ceiling (`<= 8 GiB`) for the 4-worker tier.
pub const LOW_TIER_MAX_RAM_BYTES: u64 = 8 * GIB_BYTES;

/// CPU core ceiling (`<= 4` cores) for the 4-worker tier.
pub const LOW_TIER_MAX_CORES: usize = 4;

/// Exclusive RAM threshold (`< 22 GiB`) for the 8-worker tier.
pub const MID_TIER_RAM_THRESHOLD_BYTES: u64 = 22 * GIB_BYTES;

/// Exclusive logical CPU core threshold (`< 12` cores, encompassing `< 8` physical cores)
/// for the 8-worker tier.
pub const MID_TIER_CORES_THRESHOLD: usize = 12;

/// Snapshot of host hardware capacity used to derive the soft concurrency limit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HardwareCapacity {
    /// Total physical RAM in bytes (cgroup-capped on Linux when lower).
    pub total_ram_bytes: Option<u64>,
    /// Available logical CPU cores.
    pub cpu_cores: Option<usize>,
}

/// Computes the hardware-RAM/CPU-aware soft concurrency limit, complementing [HARD_CONCURRENCY_CAP].
///
/// Rules:
/// - Explicit override `Some(n)` is honored and clamped to `1..=32`.
/// - Missing/zero hardware readings fail safe to `4`.
/// - `<= 8 GiB` RAM or `<= 4` cores -> `4`.
/// - `< 22 GiB` RAM or `< 12` cores (covering `< 8` and `< 12` core machines) -> `8`.
/// - Otherwise -> `16..=32` scaled by available RAM (2 GiB/slot) and core count, capped at `32`.
pub fn compute_soft_concurrency_limit(
    capacity: HardwareCapacity,
    explicit_override: Option<usize>,
) -> usize {
    if let Some(override_limit) = explicit_override {
        return override_limit.clamp(1, HARD_CONCURRENCY_CAP);
    }
    let (Some(ram_bytes), Some(cores)) = (capacity.total_ram_bytes, capacity.cpu_cores) else {
        return 4;
    };
    if ram_bytes == 0 || cores == 0 {
        return 4;
    }
    if ram_bytes <= LOW_TIER_MAX_RAM_BYTES || cores <= LOW_TIER_MAX_CORES {
        return 4;
    }
    if ram_bytes < MID_TIER_RAM_THRESHOLD_BYTES || cores < MID_TIER_CORES_THRESHOLD {
        return 8;
    }
    let ram_slots = usize::try_from(ram_bytes / (2 * GIB_BYTES)).unwrap_or(HARD_CONCURRENCY_CAP);
    ram_slots.min(cores).clamp(16, HARD_CONCURRENCY_CAP)
}

/// Fast, sleep-free probe of host total RAM and CPU core count.
pub fn probe_hardware_capacity() -> HardwareCapacity {
    let cpu_cores = std::thread::available_parallelism()
        .ok()
        .map(std::num::NonZeroUsize::get);
    let total_ram_bytes = probe_total_ram_bytes();
    HardwareCapacity {
        total_ram_bytes,
        cpu_cores,
    }
}

/// Parses `MemTotal:` in KiB from `/proc/meminfo` content.
pub fn parse_linux_memtotal_bytes(meminfo: &str) -> Option<u64> {
    for line in meminfo.lines() {
        let Some(rest) = line.strip_prefix("MemTotal:") else {
            continue;
        };
        let kib = rest.split_whitespace().next()?.parse::<u64>().ok()?;
        return kib.checked_mul(1024);
    }
    None
}

fn probe_total_ram_bytes() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let text = std::fs::read_to_string("/proc/meminfo").ok()?;
        let host_mem = parse_linux_memtotal_bytes(&text)?;
        let cgroup_cap = std::fs::read_to_string("/sys/fs/cgroup/memory.max")
            .ok()
            .and_then(|raw| raw.trim().parse::<u64>().ok())
            .filter(|v| *v > 0);
        Some(cgroup_cap.map_or(host_mem, |cap| host_mem.min(cap)))
    }
    #[cfg(target_os = "macos")]
    {
        let mut mem: u64 = 0;
        let mut len = std::mem::size_of::<u64>();
        let name = c"hw.memsize";
        // SAFETY: `sysctlbyname` writes at most `len` bytes into `mem`.
        let rc = unsafe {
            libc::sysctlbyname(
                name.as_ptr(),
                (&mut mem as *mut u64).cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        (rc == 0 && mem > 0).then_some(mem)
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
        status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        // SAFETY: `status.dwLength` is initialized to the exact struct size.
        let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
        (ok != 0 && status.ullTotalPhys > 0).then_some(status.ullTotalPhys)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        None
    }
}

/// Snapshot of global agent pause state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentPauseState {
    pub paused: bool,
    pub reason: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hardware_soft_concurrency_matches_ram_and_cpu_tiers() {
        let cap = |gib: u64, cores: usize| HardwareCapacity {
            total_ram_bytes: Some(gib * GIB_BYTES),
            cpu_cores: Some(cores),
        };
        // Missing/zero readings fail safe to 4.
        assert_eq!(
            compute_soft_concurrency_limit(HardwareCapacity::default(), None),
            4
        );
        assert_eq!(compute_soft_concurrency_limit(cap(0, 16), None), 4);
        assert_eq!(compute_soft_concurrency_limit(cap(64, 0), None), 4);
        // Tier 1: <= 8 GiB or <= 4 cores -> 4.
        assert_eq!(compute_soft_concurrency_limit(cap(8, 16), None), 4);
        assert_eq!(compute_soft_concurrency_limit(cap(32, 4), None), 4);
        assert_eq!(compute_soft_concurrency_limit(cap(4, 2), None), 4);
        // Tier 2: < 22 GiB or < 12 cores -> 8.
        assert_eq!(compute_soft_concurrency_limit(cap(16, 16), None), 8);
        assert_eq!(compute_soft_concurrency_limit(cap(21, 16), None), 8);
        assert_eq!(compute_soft_concurrency_limit(cap(32, 6), None), 8);
        assert_eq!(compute_soft_concurrency_limit(cap(32, 8), None), 8);
        assert_eq!(compute_soft_concurrency_limit(cap(32, 11), None), 8);
        // Tier 3: >= 22 GiB and >= 12 cores -> 16..=32.
        assert_eq!(compute_soft_concurrency_limit(cap(22, 12), None), 16);
        assert_eq!(compute_soft_concurrency_limit(cap(32, 16), None), 16);
        assert_eq!(compute_soft_concurrency_limit(cap(48, 24), None), 24);
        assert_eq!(compute_soft_concurrency_limit(cap(64, 32), None), 32);
        assert_eq!(compute_soft_concurrency_limit(cap(128, 64), None), 32);
        // Explicit override clamps cleanly to 1..=32.
        assert_eq!(compute_soft_concurrency_limit(cap(8, 4), Some(0)), 1);
        assert_eq!(compute_soft_concurrency_limit(cap(8, 4), Some(12)), 12);
        assert_eq!(compute_soft_concurrency_limit(cap(64, 32), Some(99)), 32);
    }

    #[test]
    fn linux_memtotal_parser_extracts_bytes() {
        let sample = "MemTotal:       16384000 kB\nMemFree:         2000000 kB\n";
        assert_eq!(parse_linux_memtotal_bytes(sample), Some(16_384_000 * 1024));
        assert_eq!(parse_linux_memtotal_bytes("MemFree: 100 kB\n"), None);
    }
}
