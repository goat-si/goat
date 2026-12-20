//! Pure-parser Linux `/proc/meminfo` and cgroup v2 memory/CPU pressure reader with injectable
//! fixture support.
//!
//! All path validation and hierarchy traversal uses POSIX `/`-delimited string paths so unit tests
//! exercise container memory caps, reclaimable `inactive_file` deduction, memory/CPU PSI spikes,
//! and absent-cgroup fallback deterministically on every host OS (Linux, macOS, Windows).

use std::collections::BTreeMap;

use crate::memory::{CgroupLevel, Psi, cgroup_memory};

const MAX_CGROUP_DEPTH: usize = 64;

/// Read-only text source for Linux procfs and cgroup v2 files.
pub trait LinuxPressureReader {
    fn read_to_string(&self, path: &str) -> Option<String>;
}

/// Production reader backed by the host filesystem.
#[derive(Debug, Clone, Copy, Default)]
pub struct FsLinuxPressureReader;

impl LinuxPressureReader for FsLinuxPressureReader {
    fn read_to_string(&self, path: &str) -> Option<String> {
        std::fs::read_to_string(path).ok()
    }
}

/// Deterministic in-memory fixture reader for Linux procfs and cgroup v2 pressure tests.
#[derive(Debug, Clone, Default)]
pub struct FixtureLinuxPressureReader {
    files: BTreeMap<String, String>,
}

impl FixtureLinuxPressureReader {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_file(mut self, path: impl Into<String>, contents: impl Into<String>) -> Self {
        self.files.insert(path.into(), contents.into());
        self
    }

    pub fn insert(&mut self, path: impl Into<String>, contents: impl Into<String>) {
        self.files.insert(path.into(), contents.into());
    }
}

impl LinuxPressureReader for FixtureLinuxPressureReader {
    fn read_to_string(&self, path: &str) -> Option<String> {
        self.files.get(path).cloned()
    }
}

/// Linux CPU pressure stall information (`/proc/pressure/cpu` and cgroup v2 `cpu.pressure`,
/// kernel `Documentation/accounting/psi.rst`): share of recent time, in percent, in which some
/// (and on cgroup v2 kernels >= 5.13, optionally all) runnable tasks waited for CPU.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CpuPsi {
    pub some_avg10: f64,
    pub some_avg60: f64,
    pub full_avg10: Option<f64>,
    pub full_avg60: Option<f64>,
}

impl CpuPsi {
    /// Parse `/proc/pressure/cpu` (`some` only) or cgroup v2 `cpu.pressure` (`some` + optional
    /// `full`). Returns `None` if `some` is missing/malformed or if a present `full` line is
    /// malformed.
    pub fn parse(text: &str) -> Option<Self> {
        let parse_line = |line: &str| -> Option<(f64, f64)> {
            let avg = |key: &str| -> Option<f64> {
                line.split_whitespace()
                    .find_map(|kv| kv.strip_prefix(key))
                    .and_then(|v| v.parse::<f64>().ok())
                    .filter(|v| v.is_finite() && *v >= 0.0)
            };
            Some((avg("avg10=")?, avg("avg60=")?))
        };
        let some_line = text.lines().find(|l| l.starts_with("some "))?;
        let (some_avg10, some_avg60) = parse_line(some_line)?;
        let (full_avg10, full_avg60) = match text.lines().find(|l| l.starts_with("full ")) {
            Some(full_line) => {
                let (a10, a60) = parse_line(full_line)?;
                (Some(a10), Some(a60))
            }
            None => (None, None),
        };
        Some(Self {
            some_avg10,
            some_avg60,
            full_avg10,
            full_avg60,
        })
    }

    /// The worse of two readings, field by field (system `/proc/pressure/cpu` and cgroup
    /// `cpu.pressure`).
    pub fn worst(self, other: Self) -> Self {
        let max_opt = |a: Option<f64>, b: Option<f64>| match (a, b) {
            (Some(x), Some(y)) => Some(x.max(y)),
            (Some(x), None) | (None, Some(x)) => Some(x),
            (None, None) => None,
        };
        Self {
            some_avg10: self.some_avg10.max(other.some_avg10),
            some_avg60: self.some_avg60.max(other.some_avg60),
            full_avg10: max_opt(self.full_avg10, other.full_avg10),
            full_avg60: max_opt(self.full_avg60, other.full_avg60),
        }
    }
}

/// Parsed `/proc/meminfo` summary with explicit reclaimable-cache fallback handling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemInfo {
    pub total_bytes: u64,
    pub available_bytes: u64,
    pub inactive_file_bytes: Option<u64>,
    /// True when `MemAvailable:` was absent and availability was derived from
    /// `MemFree + Inactive(file)` (or `Buffers + Cached`) `+ SReclaimable`.
    pub used_fallback: bool,
}

/// Parse `/proc/meminfo` safely using saturating arithmetic.
///
/// Uses the kernel's `MemAvailable:` whenever present. When `MemAvailable:` is absent (minimal
/// container `/proc/meminfo` views or older kernels), falls back to
/// `MemFree + Inactive(file) + SReclaimable` (or `MemFree + Buffers + Cached + SReclaimable` when
/// `Inactive(file)` is absent), clamped to `MemTotal`. Returns `None` if `MemTotal:` is missing or
/// if both `MemAvailable:` and `MemFree:` are missing.
pub fn parse_meminfo_detailed(text: &str) -> Option<MemInfo> {
    let kb_bytes = |key: &str| -> Option<u64> {
        text.lines()
            .find(|l| l.starts_with(key))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|v| v.parse::<u64>().ok())
            .map(|v| v.saturating_mul(1024))
    };
    let total_bytes = kb_bytes("MemTotal:")?;
    let inactive_file_bytes = kb_bytes("Inactive(file):");
    if let Some(available) = kb_bytes("MemAvailable:") {
        return Some(MemInfo {
            total_bytes,
            available_bytes: available,
            inactive_file_bytes,
            used_fallback: false,
        });
    }
    let mem_free = kb_bytes("MemFree:")?;
    let sreclaimable = kb_bytes("SReclaimable:").unwrap_or(0);
    let file_cache = match inactive_file_bytes {
        Some(inactive_file) => inactive_file,
        None => kb_bytes("Buffers:")
            .unwrap_or(0)
            .saturating_add(kb_bytes("Cached:").unwrap_or(0)),
    };
    let available_bytes = mem_free
        .saturating_add(file_cache)
        .saturating_add(sreclaimable)
        .min(total_bytes);
    Some(MemInfo {
        total_bytes,
        available_bytes,
        inactive_file_bytes,
        used_fallback: true,
    })
}

/// Validate a POSIX absolute path (starts with `/`, no NUL, no `\`, no `.` or `..` segments).
fn validate_posix_abs_path(path: &str) -> Option<Vec<&str>> {
    if !path.starts_with('/') || path.contains('\0') || path.contains('\\') {
        return None;
    }
    let mut segments = Vec::new();
    for seg in path.split('/').skip(1) {
        if seg.is_empty() {
            continue;
        }
        if seg == "." || seg == ".." {
            return None;
        }
        segments.push(seg);
    }
    Some(segments)
}

fn format_posix_abs_path(segments: &[&str]) -> String {
    if segments.is_empty() {
        "/".to_owned()
    } else {
        format!("/{}", segments.join("/"))
    }
}

fn unescape_mountinfo(s: &str) -> Option<String> {
    let mut out = Vec::new();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' {
            let digits = b.get(i + 1..i + 4)?;
            if !digits.iter().all(|c| (b'0'..=b'7').contains(c)) {
                return None;
            }
            let n = u32::from(digits[0] - b'0') * 64
                + u32::from(digits[1] - b'0') * 8
                + u32::from(digits[2] - b'0');
            out.push(u8::try_from(n).ok()?);
            i += 4;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Parse `/proc/self/cgroup` for the unified cgroup v2 hierarchy line (`0::<path>`).
pub fn parse_self_cgroup_v2(text: &str) -> Option<String> {
    let raw = text
        .lines()
        .find_map(|line| line.strip_prefix("0::"))?
        .trim();
    let segments = validate_posix_abs_path(raw)?;
    Some(format_posix_abs_path(&segments))
}

/// Resolve a cgroup v2 mount point and relative membership path from `/proc/self/mountinfo` and
/// `/proc/self/cgroup` `0::<own>`. Rejects traversal, backslash, NUL, and malformed escapes.
pub fn resolve_cgroup_v2_mount(mountinfo: &str, own: &str) -> Option<(String, String)> {
    let own_segs = validate_posix_abs_path(own.trim())?;
    mountinfo
        .lines()
        .filter_map(|line| {
            let (before, after) = line.split_once(" - ")?;
            if after.split_whitespace().next()? != "cgroup2" {
                return None;
            }
            let mut fields = before.split_whitespace();
            let root_raw = unescape_mountinfo(fields.nth(3)?)?;
            let mount_raw = unescape_mountinfo(fields.next()?)?;
            let root_segs = validate_posix_abs_path(&root_raw)?;
            let mount_segs = validate_posix_abs_path(&mount_raw)?;
            if own_segs.len() < root_segs.len() || own_segs[..root_segs.len()] != root_segs[..] {
                return None;
            }
            let relative = own_segs[root_segs.len()..].join("/");
            Some((
                root_segs.len(),
                format_posix_abs_path(&mount_segs),
                relative,
            ))
        })
        .max_by_key(|(depth, _, _)| *depth)
        .map(|(_, mount, relative)| (mount, relative))
}

/// Returns true when a cgroup v2 `cpu.max` file declares a finite CPU quota (`"<quota> <period>"`
/// where `quota != "max"`, `quota > 0`, and `period > 0`).
pub fn is_cpu_max_constrained(text: &str) -> bool {
    let Some(line) = text.lines().map(str::trim).find(|l| !l.is_empty()) else {
        return false;
    };
    let mut parts = line.split_whitespace();
    let (Some(quota), Some(period), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    if quota == "max" {
        return false;
    }
    quota.parse::<u64>().is_ok_and(|q| q > 0) && period.parse::<u64>().is_ok_and(|p| p > 0)
}

fn posix_join(dir: &str, child: &str) -> String {
    if dir == "/" {
        format!("/{child}")
    } else {
        format!("{dir}/{child}")
    }
}

/// Walk cgroup v2 hierarchy directories from leaf up to and including `mount_root`, bounded to
/// `MAX_CGROUP_DEPTH`. Returns empty if either path is invalid.
pub fn cgroup_v2_walk_dirs(mount_root: &str, relative: &str) -> Vec<String> {
    let Some(mount_segs) = validate_posix_abs_path(mount_root.trim()) else {
        return Vec::new();
    };
    let rel_trimmed = relative.trim().trim_matches('/');
    let mut rel_segs = Vec::new();
    if !rel_trimmed.is_empty() {
        if rel_trimmed.contains('\0') || rel_trimmed.contains('\\') {
            return Vec::new();
        }
        for seg in rel_trimmed.split('/') {
            if seg.is_empty() || seg == "." || seg == ".." {
                return Vec::new();
            }
            rel_segs.push(seg);
        }
    }
    let mut dirs = Vec::new();
    let total_steps = rel_segs.len().saturating_add(1).min(MAX_CGROUP_DEPTH);
    for step in 0..total_steps {
        let keep = rel_segs.len().saturating_sub(step);
        let mut combined: Vec<&str> = Vec::with_capacity(mount_segs.len() + keep);
        combined.extend_from_slice(&mount_segs);
        combined.extend_from_slice(&rel_segs[..keep]);
        dirs.push(format_posix_abs_path(&combined));
    }
    dirs
}

fn is_finite_u64(text: Option<String>) -> bool {
    text.and_then(|s| s.trim().parse::<u64>().ok()).is_some()
}

/// Combined Linux memory, container cap, and memory/CPU PSI reading produced from a
/// [`LinuxPressureReader`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LinuxPressureReading {
    pub memory_available_bytes: u64,
    pub memory_total_bytes: u64,
    /// Whole-machine `(MemAvailable, MemTotal)` when a limited cgroup capped the reported values.
    pub machine_memory: Option<(u64, u64)>,
    pub memory_psi: Option<Psi>,
    pub cpu_psi: Option<CpuPsi>,
    /// Reclaimable `inactive_file` bytes deducted at the tightest limiting cgroup level, if any.
    pub cgroup_inactive_file_bytes: Option<u64>,
}

impl LinuxPressureReading {
    /// Convert into a [`crate::probe::Reading`] for [`goat2_host_kit::pressure`] evaluation.
    pub fn to_fleet_reading(self) -> crate::probe::Reading {
        crate::probe::Reading {
            memory_available_bytes: Some(self.memory_available_bytes),
            memory_total_bytes: Some(self.memory_total_bytes),
            memory_psi: self.memory_psi,
            cpu_psi: self.cpu_psi,
            machine_memory: self.machine_memory,
            ..crate::probe::Reading::default()
        }
    }
}

/// Read Linux host and cgroup v2 memory/CPU pressure through an injectable [`LinuxPressureReader`].
///
/// - Parses `/proc/meminfo` (with reclaimable-cache fallback if `MemAvailable:` is absent).
/// - Parses system `/proc/pressure/memory` and `/proc/pressure/cpu`.
/// - When `/proc/self/cgroup` and `/proc/self/mountinfo` resolve a cgroup v2 mount, walks from the
///   leaf up to the mount root to apply tightest `memory.max` / `memory.current` / `inactive_file`
///   caps and merge worst `memory.pressure` and `cpu.pressure` across the leaf and constrained
///   ancestors.
/// - Cleanly falls back to host-only `/proc/meminfo` and system PSI when cgroup v2 files are
///   absent or unreadable.
pub fn read_linux_pressure(reader: &dyn LinuxPressureReader) -> Option<LinuxPressureReading> {
    let meminfo = parse_meminfo_detailed(&reader.read_to_string("/proc/meminfo")?)?;
    let machine = (meminfo.available_bytes, meminfo.total_bytes);

    let mut memory_psi = reader
        .read_to_string("/proc/pressure/memory")
        .and_then(|text| Psi::parse(&text));
    let mut cpu_psi = reader
        .read_to_string("/proc/pressure/cpu")
        .and_then(|text| CpuPsi::parse(&text));

    let mut levels = Vec::new();
    let mut tightest_inactive_file: Option<(u64, u64)> = None;

    if let (Some(own), Some(mountinfo)) = (
        reader
            .read_to_string("/proc/self/cgroup")
            .and_then(|text| parse_self_cgroup_v2(&text)),
        reader.read_to_string("/proc/self/mountinfo"),
    ) && let Some((mount_root, relative)) = resolve_cgroup_v2_mount(&mountinfo, &own)
    {
        for (depth, dir) in cgroup_v2_walk_dirs(&mount_root, &relative)
            .into_iter()
            .enumerate()
        {
            let mem_max = reader.read_to_string(&posix_join(&dir, "memory.max"));
            let mem_high = reader.read_to_string(&posix_join(&dir, "memory.high"));
            let mem_current = reader.read_to_string(&posix_join(&dir, "memory.current"));
            let mem_stat = reader.read_to_string(&posix_join(&dir, "memory.stat"));

            if let (Some(max_s), Some(cur_s)) = (mem_max.as_deref(), mem_current.as_deref())
                && let Some(level) =
                    CgroupLevel::parse(max_s, cur_s, mem_stat.as_deref().unwrap_or(""))
            {
                let avail = level.available();
                let replace =
                    tightest_inactive_file.is_none_or(|(best_avail, _)| avail < best_avail);
                if replace {
                    tightest_inactive_file = Some((avail, level.inactive_file));
                }
                levels.push(level);
            }

            let mem_constrained = is_finite_u64(mem_max) || is_finite_u64(mem_high);
            if (depth == 0 || mem_constrained)
                && let Some(cg_mem_psi) = reader
                    .read_to_string(&posix_join(&dir, "memory.pressure"))
                    .and_then(|text| Psi::parse(&text))
            {
                memory_psi = Some(memory_psi.map_or(cg_mem_psi, |acc| acc.worst(cg_mem_psi)));
            }

            let cpu_constrained = reader
                .read_to_string(&posix_join(&dir, "cpu.max"))
                .is_some_and(|text| is_cpu_max_constrained(&text));
            if (depth == 0 || cpu_constrained)
                && let Some(cg_cpu_psi) = reader
                    .read_to_string(&posix_join(&dir, "cpu.pressure"))
                    .and_then(|text| CpuPsi::parse(&text))
            {
                cpu_psi = Some(cpu_psi.map_or(cg_cpu_psi, |acc| acc.worst(cg_cpu_psi)));
            }
        }
    }

    let (memory_available_bytes, memory_total_bytes) = cgroup_memory(&levels, machine.0, machine.1);
    let capped = (memory_available_bytes, memory_total_bytes) != machine;

    Some(LinuxPressureReading {
        memory_available_bytes,
        memory_total_bytes,
        machine_memory: capped.then_some(machine),
        memory_psi,
        cpu_psi,
        cgroup_inactive_file_bytes: tightest_inactive_file.map(|(_, inactive)| inactive),
    })
}

#[cfg(test)]
#[path = "linux_pressure_tests.rs"]
mod tests;
