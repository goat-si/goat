//! On macOS, count file cache as available and use kernel pressure and swap-ins to detect
//! shortages. Linux reports `MemAvailable` and the time tasks stall on memory.

use std::time::Duration;

pub use crate::linux_pressure::CpuPsi;

/// Kernel pressure from `kern.memorystatus_vm_pressure_level` (1 normal, 2 warning, 4 critical).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum KernelPressure {
    Normal,
    Warn,
    Critical,
}

impl KernelPressure {
    /// The sysctl's value; None for a value the kernel does not define.
    pub fn from_sysctl(value: i64) -> Option<Self> {
        match value {
            1 => Some(Self::Normal),
            2 => Some(Self::Warn),
            4 => Some(Self::Critical),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Warn => "warn",
            Self::Critical => "critical",
        }
    }
}

/// Mach VM page counts as reported by `vm_stat`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MacVm {
    pub page_size: u64,
    /// vm_stat "Pages free": free_count less speculative_count (Mach's free_count includes them).
    pub free: u64,
    pub active: u64,
    pub inactive: u64,
    pub speculative: u64,
    pub wired: u64,
    pub purgeable: u64,
    /// external_page_count: file cache.
    pub file_backed: u64,
    pub anonymous: u64,
    /// compressor_page_count: the RAM the compressor occupies (not the pages it stores).
    pub compressor: u64,
    /// Lifetime page-size units read back from swap.
    pub swapins: u64,
    /// Lifetime page-size units written to swap.
    pub swapouts: u64,
}

impl MacVm {
    /// Require the page size and all counters used here from one `vm_stat` snapshot.
    pub fn from_vm_stat(text: &str) -> Option<Self> {
        let page_size = text
            .split("page size of ")
            .nth(1)?
            .split_whitespace()
            .next()?
            .parse()
            .ok()?;
        let field = |label: &str| -> Option<u64> {
            text.lines().find_map(|line| {
                let rest = line.trim().strip_prefix(label)?.strip_prefix(':')?;
                rest.trim().trim_end_matches('.').parse().ok()
            })
        };
        Some(Self {
            page_size,
            free: field("Pages free")?,
            active: field("Pages active")?,
            inactive: field("Pages inactive")?,
            speculative: field("Pages speculative")?,
            wired: field("Pages wired down")?,
            purgeable: field("Pages purgeable")?,
            file_backed: field("File-backed pages")?,
            anonymous: field("Anonymous pages")?,
            compressor: field("Pages occupied by compressor")?,
            swapins: field("Swapins")?,
            swapouts: field("Swapouts")?,
        })
    }

    /// Activity Monitor's Memory Used: App Memory (anonymous less purgeable) + Wired + Compressed.
    pub fn used_bytes(&self) -> u64 {
        let pages = self
            .anonymous
            .saturating_sub(self.purgeable)
            .saturating_add(self.wired)
            .saturating_add(self.compressor);
        pages.saturating_mul(self.page_size)
    }

    /// Available memory includes free pages and cached files.
    pub fn available_bytes(&self, total: u64) -> u64 {
        total.saturating_sub(self.used_bytes().min(total))
    }

    /// Legacy comparison only. Free, inactive and speculative pages can include idle app memory.
    pub fn free_inactive_bytes(&self) -> u64 {
        (self.free + self.inactive + self.speculative).saturating_mul(self.page_size)
    }

    /// Activity Monitor's Cached Files: file-backed and purgeable pages.
    pub fn cached_bytes(&self) -> u64 {
        (self.file_backed + self.purgeable).saturating_mul(self.page_size)
    }
}

/// Swap bytes per second. Reject counter resets and zero elapsed time. Mach pageouts include files.
pub fn swap_rate(before: &MacVm, after: &MacVm, elapsed: Duration) -> Option<f64> {
    let secs = elapsed.as_secs_f64();
    if secs <= 0.0 || after.page_size == 0 {
        return None;
    }
    let pages = after
        .swapins
        .checked_sub(before.swapins)?
        .checked_add(after.swapouts.checked_sub(before.swapouts)?)?;
    Some(pages as f64 * after.page_size as f64 / secs)
}

/// Percentage of time some or all non-idle tasks stalled on memory.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Psi {
    pub some_avg10: f64,
    pub some_avg60: f64,
    pub full_avg10: f64,
    pub full_avg60: f64,
}

impl Psi {
    /// Parse /proc/pressure/memory. None unless both the some and the full line are there.
    pub fn parse(text: &str) -> Option<Self> {
        let line = |kind: &str| -> Option<(f64, f64)> {
            let line = text.lines().find(|l| l.starts_with(kind))?;
            let avg = |key: &str| -> Option<f64> {
                line.split_whitespace()
                    .find_map(|kv| kv.strip_prefix(key))
                    .and_then(|v| v.parse::<f64>().ok())
                    .filter(|v| v.is_finite() && *v >= 0.0)
            };
            Some((avg("avg10=")?, avg("avg60=")?))
        };
        let (some_avg10, some_avg60) = line("some ")?;
        let (full_avg10, full_avg60) = line("full ")?;
        Some(Self {
            some_avg10,
            some_avg60,
            full_avg10,
            full_avg60,
        })
    }
}

/// (MemAvailable, MemTotal) in bytes from /proc/meminfo.
pub fn parse_meminfo(text: &str) -> Option<(u64, u64)> {
    let info = crate::linux_pressure::parse_meminfo_detailed(text)?;
    Some((info.available_bytes, info.total_bytes))
}

/// One recorded macOS sample with a timestamp, sysctl values and `vm_stat` counters.
#[derive(Debug, Clone, PartialEq)]
pub struct MacRecord {
    pub name: String,
    pub at_secs: u64,
    pub kernel: Option<KernelPressure>,
    pub total_bytes: u64,
    pub vm: MacVm,
}

/// Every snapshot in one recording, in order. Snapshots that do not parse are left out.
pub fn mac_recording(text: &str) -> Vec<MacRecord> {
    text.split("### ")
        .skip(1)
        .filter_map(|section| {
            let mut head = section.lines().next()?.split_whitespace();
            let name = head.next()?.to_owned();
            let at_secs = head.next()?.parse().ok()?;
            let sysctl = |key: &str| -> Option<i64> {
                section
                    .lines()
                    .find_map(|l| l.strip_prefix(key)?.strip_prefix(':')?.trim().parse().ok())
            };
            Some(MacRecord {
                name,
                at_secs,
                kernel: sysctl("kern.memorystatus_vm_pressure_level")
                    .and_then(KernelPressure::from_sysctl),
                total_bytes: u64::try_from(sysctl("hw.memsize")?).ok()?,
                vm: MacVm::from_vm_stat(section)?,
            })
        })
        .collect()
}

/// One Windows memory reading (GlobalMemoryStatusEx and QueryMemoryResourceNotification).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WinMem {
    pub total: u64,
    /// ullAvailPhys: standby + free + zeroed pages, Task Manager's Available.
    pub available: u64,
    /// ullTotalPageFile: the commit limit (RAM plus paging files), not the paging file.
    pub commit_limit: u64,
    /// ullTotalPageFile - ullAvailPageFile: the commit charge.
    pub committed: u64,
    /// Windows' own low-memory event (LowMemoryResourceNotification) is signalled.
    pub low_memory: Option<bool>,
}

impl WinMem {
    /// The commit charge as a share of the commit limit, 0 to 1.
    pub fn commit_ratio(&self) -> Option<f64> {
        (self.commit_limit > 0)
            .then(|| self.committed.min(self.commit_limit) as f64 / self.commit_limit as f64)
    }
}

/// One timestamped `winmem.ps1` sample of Windows memory and paging counters.
#[derive(Debug, Clone, PartialEq)]
pub struct WinRecord {
    pub name: String,
    pub at_secs: u64,
    pub mem: WinMem,
    /// Memory\Page Reads/sec (hard-fault reads, file and paging-file reads alike).
    pub page_reads_per_sec: Option<u64>,
    /// Paging File(_Total)\% Usage.
    pub paging_file_percent: Option<u64>,
}

/// Every snapshot in one Windows recording, in order. Snapshots that do not parse are left out.
pub fn win_recording(text: &str) -> Vec<WinRecord> {
    text.split("### ")
        .skip(1)
        .filter_map(|section| {
            let mut head = section.lines().next()?.split_whitespace();
            let name = head.next()?.to_owned();
            let at_secs = head.next()?.parse().ok()?;
            let raw = |key: &str| -> Option<&str> {
                section
                    .lines()
                    .find_map(|l| l.trim().strip_prefix(key)?.strip_prefix(':').map(str::trim))
            };
            let num = |key: &str| raw(key).and_then(|v| v.parse::<u64>().ok());
            let total_page_file = num("TotalPageFile")?;
            Some(WinRecord {
                name,
                at_secs,
                mem: WinMem {
                    total: num("TotalPhys")?,
                    available: num("AvailPhys")?,
                    commit_limit: total_page_file,
                    committed: total_page_file.saturating_sub(num("AvailPageFile")?),
                    low_memory: raw("LowMemoryNotification")
                        .map(|v| v.eq_ignore_ascii_case("true")),
                },
                page_reads_per_sec: num("PageReadsPersec"),
                paging_file_percent: num("PagingFilePercentUsage"),
            })
        })
        .collect()
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CgroupLevel {
    pub max: u64,
    pub current: u64,
    /// memory.stat inactive_file: file cache the kernel reclaims first.
    pub inactive_file: u64,
}

impl CgroupLevel {
    /// Skip unlimited or unparseable cgroup levels.
    pub fn parse(max: &str, current: &str, stat: &str) -> Option<Self> {
        let inactive_file = stat
            .lines()
            .find_map(|l| l.strip_prefix("inactive_file "))
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(0);
        Some(Self {
            max: max.trim().parse().ok()?,
            current: current.trim().parse().ok()?,
            inactive_file,
        })
    }

    /// Subtract usage excluding reclaimable inactive file cache from the limit.
    pub fn available(&self) -> u64 {
        self.max
            .saturating_sub(self.current.saturating_sub(self.inactive_file))
    }
}

/// Cap available and total bytes independently at the tightest cgroup and host values.
pub fn cgroup_memory(levels: &[CgroupLevel], available: u64, total: u64) -> (u64, u64) {
    levels.iter().fold((available, total), |(a, t), level| {
        (a.min(level.available()), t.min(level.max))
    })
}

/// Include the mount root because a container's entire cgroup namespace can be rooted at `/`.
/// Skip unreadable levels on the way up from the process's own cgroup.
pub fn cgroup_levels(root: &std::path::Path, own: &str) -> Vec<(CgroupLevel, std::path::PathBuf)> {
    let mut dir = root.join(own.trim().trim_start_matches('/'));
    let mut levels = Vec::new();
    for _ in 0..64 {
        if !dir.starts_with(root) {
            break;
        }
        let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap_or_default();
        if let Some(level) = CgroupLevel::parse(
            &read("memory.max"),
            &read("memory.current"),
            &read("memory.stat"),
        ) {
            levels.push((level, dir.clone()));
        }
        if dir == root || !dir.pop() {
            break;
        }
    }
    levels
}

/// Resolve non-root mounts and reject traversal or malformed escapes.
#[cfg(target_os = "linux")]
pub fn resolve_cgroup_mount(mountinfo: &str, own: &str) -> Option<(std::path::PathBuf, String)> {
    use std::path::{Component, Path, PathBuf};
    fn unescape(s: &str) -> Option<String> {
        let mut out = Vec::new();
        let b = s.as_bytes();
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'\\' {
                let digits = b.get(i + 1..i + 4)?;
                if !digits.iter().all(|c| (b'0'..=b'7').contains(c)) {
                    return None;
                }
                let n = (digits[0] - b'0') as u32 * 64
                    + (digits[1] - b'0') as u32 * 8
                    + (digits[2] - b'0') as u32;
                out.push(u8::try_from(n).ok()?);
                i += 4;
            } else {
                out.push(b[i]);
                i += 1;
            }
        }
        String::from_utf8(out).ok()
    }
    let own = Path::new(own.trim());
    if !own.is_absolute()
        || own
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return None;
    }
    mountinfo
        .lines()
        .filter_map(|line| {
            let (before, after) = line.split_once(" - ")?;
            if after.split_whitespace().next()? != "cgroup2" {
                return None;
            }
            let mut fields = before.split_whitespace();
            let root = unescape(fields.nth(3)?)?;
            let mount = PathBuf::from(unescape(fields.next()?)?);
            let root = Path::new(&root);
            if !root.is_absolute()
                || !mount.is_absolute()
                || root
                    .components()
                    .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
                || mount
                    .components()
                    .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
            {
                return None;
            }
            let relative = own.strip_prefix(root).ok()?.to_str()?.to_owned();
            Some((root.components().count(), mount, relative))
        })
        .max_by_key(|(depth, _, _)| *depth)
        .map(|(_, mount, relative)| (mount, relative))
}

/// Include the leaf and constrained ancestors even when usage or statistics are unreadable.
#[cfg(target_os = "linux")]
pub fn cgroup_pressure_dirs(root: &std::path::Path, own: &str) -> Vec<std::path::PathBuf> {
    use std::path::{Component, Path};
    let own = Path::new(own.trim().trim_start_matches('/'));
    if own.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Vec::new();
    }
    let mut dir = root.join(own);
    let mut dirs = Vec::new();
    for depth in 0..64 {
        let constrained = ["memory.high", "memory.max"].iter().any(|name| {
            std::fs::read_to_string(dir.join(name))
                .ok()
                .and_then(|s| s.trim().parse::<u64>().ok())
                .is_some()
        });
        if depth == 0 || constrained {
            dirs.push(dir.clone());
        }
        if dir == root || !dir.pop() {
            break;
        }
    }
    dirs
}

/// Combine the system PSI reading with every discovered cgroup PSI reading.
#[cfg(target_os = "linux")]
pub fn cgroup_psi(dirs: &[std::path::PathBuf], system: Option<Psi>) -> Option<Psi> {
    dirs.iter()
        .filter_map(|dir| std::fs::read_to_string(dir.join("memory.pressure")).ok())
        .filter_map(|s| Psi::parse(&s))
        .fold(system, |acc, p| Some(acc.map_or(p, |a| a.worst(p))))
}

#[cfg(target_os = "linux")]
fn current_cgroup_mount() -> Option<(std::path::PathBuf, String)> {
    let own = std::fs::read_to_string("/proc/self/cgroup")
        .ok()?
        .lines()
        .find_map(|line| line.strip_prefix("0::").map(str::to_owned))?;
    resolve_cgroup_mount(&std::fs::read_to_string("/proc/self/mountinfo").ok()?, &own)
}

#[cfg(target_os = "linux")]
pub fn current_cgroup_levels() -> Vec<(CgroupLevel, std::path::PathBuf)> {
    current_cgroup_mount()
        .map(|(mount, own)| cgroup_levels(&mount, &own))
        .unwrap_or_default()
}

/// Capacity and PSI sources from one membership and mount snapshot.
#[cfg(target_os = "linux")]
pub fn current_cgroup_memory_sources() -> (
    Vec<(CgroupLevel, std::path::PathBuf)>,
    Vec<std::path::PathBuf>,
) {
    current_cgroup_mount()
        .map(|(mount, own)| {
            (
                cgroup_levels(&mount, &own),
                cgroup_pressure_dirs(&mount, &own),
            )
        })
        .unwrap_or_default()
}

#[cfg(target_os = "linux")]
pub fn current_cgroup_pressure_dirs() -> Vec<std::path::PathBuf> {
    current_cgroup_mount()
        .map(|(mount, own)| cgroup_pressure_dirs(&mount, &own))
        .unwrap_or_default()
}

impl Psi {
    /// The worse of two readings, field by field (the machine's and a limited cgroup's).
    pub fn worst(self, other: Psi) -> Psi {
        Psi {
            some_avg10: self.some_avg10.max(other.some_avg10),
            some_avg60: self.some_avg60.max(other.some_avg60),
            full_avg10: self.full_avg10.max(other.full_avg10),
            full_avg60: self.full_avg60.max(other.full_avg60),
        }
    }
}

#[cfg(test)]
mod tests;
