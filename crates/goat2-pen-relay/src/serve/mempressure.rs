//! cgroup v2 memory pressure (`mempressure.go`, `mempressure_linux.go`, `mempressure_other.go`): whether this
//! process should refuse new relay sockets. The core (P3-A) asks [`crate::MemoryPressure::tight`] before each
//! upgrade and refuses with [`crate::contract::CODE_TRY_AGAIN_LATER`] when it is.

use std::path::{Path, PathBuf};

use crate::service::MemoryPressure;

/// `memoryHeadroomTight`: true when even the reclaimable file cache (`inactive_file` and `active_file` in
/// `memory.stat`) would leave under 10% of the cgroup limit free. A missing, unlimited (`max`) or unreadable limit
/// is not tight, nor is an unreadable current usage.
pub fn memory_headroom_tight(max_raw: &str, current_raw: &str, stat: &str) -> bool {
    let max_raw = max_raw.trim();
    if max_raw.is_empty() || max_raw == "max" {
        return false;
    }
    let Ok(limit) = max_raw.parse::<u64>() else {
        return false;
    };
    if limit == 0 {
        return false;
    }
    let Ok(current) = current_raw.trim().parse::<u64>() else {
        return false;
    };
    let mut reclaim: u64 = 0;
    for line in stat.split('\n') {
        let Some((key, val)) = line.split_once(' ') else {
            continue;
        };
        if key != "inactive_file" && key != "active_file" {
            continue;
        }
        // strconv.ParseUint takes the rest of the line as is: a trailing space or \r fails it, as in Go.
        let Ok(n) = val.parse::<u64>() else {
            continue;
        };
        reclaim = reclaim.wrapping_add(n);
    }
    let used = current.saturating_sub(reclaim);
    if used > limit {
        return true;
    }
    let avail = limit - used;
    avail.wrapping_mul(10) < limit
}

/// The cgroup v2 check of `mempressure_linux.go` over a cgroup directory (`/sys/fs/cgroup` in production). Off
/// Linux, [`CgroupMemoryPressure::system`] is never tight (`mempressure_other.go`).
#[derive(Clone, Debug)]
pub struct CgroupMemoryPressure {
    dir: Option<PathBuf>,
}

impl CgroupMemoryPressure {
    /// The process's own cgroup on Linux (`/sys/fs/cgroup`); a check that is never tight elsewhere.
    pub fn system() -> Self {
        if cfg!(target_os = "linux") {
            CgroupMemoryPressure {
                dir: Some(PathBuf::from("/sys/fs/cgroup")),
            }
        } else {
            CgroupMemoryPressure { dir: None }
        }
    }

    /// The check over another cgroup v2 directory (tests).
    pub fn at(dir: impl Into<PathBuf>) -> Self {
        CgroupMemoryPressure {
            dir: Some(dir.into()),
        }
    }
}

/// `readCgroupFile`: the file, or empty when it cannot be read.
fn read_cgroup_file(path: &Path) -> String {
    std::fs::read(path)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default()
}

impl MemoryPressure for CgroupMemoryPressure {
    fn tight(&self) -> bool {
        let Some(dir) = &self.dir else {
            return false;
        };
        memory_headroom_tight(
            &read_cgroup_file(&dir.join("memory.max")),
            &read_cgroup_file(&dir.join("memory.current")),
            &read_cgroup_file(&dir.join("memory.stat")),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn p3d_headroom_counts_file_cache_as_reclaimable() {
        // 1000 limit, 950 used of which 100 is file cache: 150 free, not tight.
        let stat = "anon 850\ninactive_file 60\nactive_file 40\n";
        assert!(!memory_headroom_tight("1000\n", "950\n", stat));
        // Without the cache only 50 (5%) is free: tight.
        assert!(memory_headroom_tight("1000", "950", "anon 950\n"));
        // Exactly 10% free is not tight; just under is.
        assert!(!memory_headroom_tight("1000", "900", ""));
        assert!(memory_headroom_tight("1000", "901", ""));
        // Usage past the limit is tight.
        assert!(memory_headroom_tight("1000", "1200", ""));
        // Cache larger than usage leaves nothing used.
        assert!(!memory_headroom_tight("1000", "10", "inactive_file 50\n"));
    }

    #[test]
    fn p3d_missing_unlimited_or_unreadable_cgroups_are_not_tight() {
        for (max, cur) in [
            ("", "5"),
            ("max\n", "5"),
            ("0", "5"),
            ("x", "5"),
            ("-1", "5"),
            ("100", ""),
            ("100", "x"),
        ] {
            assert!(!memory_headroom_tight(max, cur, ""), "{max:?} {cur:?}");
        }
        // A malformed stat line is skipped, as Go's ParseUint error.
        assert!(memory_headroom_tight(
            "1000",
            "950",
            "inactive_file x\nactive_file 10 \n"
        ));
    }

    #[test]
    fn p3d_cgroup_directory_is_read_through_the_trait() {
        let dir = tempfile::tempdir().unwrap();
        let p = CgroupMemoryPressure::at(dir.path());
        assert!(!p.tight(), "no files: not tight");
        std::fs::write(dir.path().join("memory.max"), "1000\n").unwrap();
        std::fs::write(dir.path().join("memory.current"), "990\n").unwrap();
        std::fs::write(dir.path().join("memory.stat"), "active_file 10\n").unwrap();
        assert!(p.tight());
        std::fs::write(dir.path().join("memory.stat"), "active_file 500\n").unwrap();
        assert!(!p.tight());
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn p3d_off_linux_the_system_check_is_never_tight() {
        assert!(!CgroupMemoryPressure::system().tight());
    }
}
