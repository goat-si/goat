//! Host pressure (v1 ADR-0020, lifted from apps/server/src/fleet/pressure/pressureModel.ts and
//! resourceTelemetry/HostResources.ts @916b5ccc1b2): the machine's load, CPU, free memory, free
//! disk and the host's own runtime stalls, classified ok / elevated / critical with v1's
//! thresholds, sustain and recovery. Run admission reads the level (owner decision 2026-11-29,
//! PRD decisions.md: no fixed run cap; new runs wait only while the host is critical).
//!
//! Memory differs from v1 (lane goat2_fleet_macos_memory_pressure,
//! docs/lanes/goat2_fleet_macos_memory_pressure.md): macOS fills its memory with file cache and
//! compressed pages on purpose, so on a Mac memory is judged by the kernel's own pressure level and
//! by swap traffic, never by free pages; Linux keeps v1's MemAvailable thresholds (capped by a
//! limited cgroup) and adds PSI; Windows keeps them on Task Manager's Available and adds the commit
//! charge and Windows' own low-memory event.

use std::time::{Duration, SystemTime};

pub use goat2_fleet::linux_pressure::{
    FixtureLinuxPressureReader, FsLinuxPressureReader, LinuxPressureReader, LinuxPressureReading,
    read_linux_pressure,
};
pub use goat2_fleet::memory::{CpuPsi, KernelPressure, Psi};

mod state;
pub use state::{Snapshot, State};
mod monitor;
pub use monitor::{Monitor, Sampler, SystemSampler};

/// v1 HostPressureLevel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Ok,
    Elevated,
    Critical,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Ok => "ok",
            Level::Elevated => "elevated",
            Level::Critical => "critical",
        }
    }
}

/// v1 HostPressureSignal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    Load,
    Cpu,
    Memory,
    Disk,
    EventLoop,
    Thermal,
}

impl Signal {
    pub fn as_str(self) -> &'static str {
        match self {
            Signal::Load => "load",
            Signal::Cpu => "cpu",
            Signal::Memory => "memory",
            Signal::Disk => "disk",
            Signal::EventLoop => "event_loop",
            Signal::Thermal => "thermal",
        }
    }
}

/// v1 HostPressureReason: one reading that pushed the level up.
#[derive(Debug, Clone, PartialEq)]
pub struct Reason {
    pub signal: Signal,
    pub level: Level,
    pub message: String,
}

/// v1 DEFAULT_HOST_PRESSURE_SETTINGS (the parts admission uses).
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub elevated_load_per_core: f64,
    pub critical_load_per_core: f64,
    pub elevated_cpu_percent: f64,
    pub critical_event_loop_delay_ms: u64,
    pub elevated_memory_free_percent: f64,
    pub critical_memory_free_percent: f64,
    /// macOS: swap traffic (MiB/s written to and read back from swap) that, held for the sustain
    /// time, raises the level. The kernel's own warn (elevated) and critical (critical) always
    /// count; free memory never does on a Mac. 0 turns the check off.
    pub elevated_swap_mib_per_sec: f64,
    pub critical_swap_mib_per_sec: f64,
    /// Linux PSI: the share of the last minute in which some task waited on memory (some avg60,
    /// elevated), and of the last 10 s in which every non-idle task did (full avg10, critical), in
    /// percent. 0 turns the check off.
    pub elevated_memory_psi_some_percent: f64,
    pub critical_memory_psi_full_percent: f64,
    /// Linux CPU PSI (`/proc/pressure/cpu` and cgroup v2 `cpu.pressure`): share of the last minute
    /// (`some avg60`, elevated) and last 10 s (`some avg10`, critical) in which runnable tasks
    /// waited for CPU, in percent. 0 turns the check off.
    pub elevated_cpu_psi_some_percent: f64,
    pub critical_cpu_psi_some_percent: f64,
    /// Windows: the commit charge as a percent of the commit limit (RAM plus paging files).
    /// Allocations fail at 100%; Windows grows a system-managed paging file past 90%. 0 turns the
    /// check off.
    pub elevated_commit_percent: f64,
    pub critical_commit_percent: f64,
    pub elevated_disk_free_gib: f64,
    pub critical_disk_free_gib: f64,
    pub elevated_disk_free_percent: f64,
    pub critical_disk_free_percent: f64,
    /// How long an elevated reading must hold before the level rises.
    pub sustain: Duration,
    /// How long every reading must stay clear before the level falls.
    pub recover: Duration,
    pub critical_recover: Duration,
    pub hard_admission_enabled: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            elevated_load_per_core: 1.5,
            critical_load_per_core: 3.0,
            elevated_cpu_percent: 90.0,
            critical_event_loop_delay_ms: 5_000,
            elevated_memory_free_percent: 10.0,
            critical_memory_free_percent: 5.0,
            elevated_swap_mib_per_sec: 16.0,
            critical_swap_mib_per_sec: 128.0,
            elevated_memory_psi_some_percent: 10.0,
            critical_memory_psi_full_percent: 20.0,
            elevated_cpu_psi_some_percent: 25.0,
            critical_cpu_psi_some_percent: 60.0,
            elevated_commit_percent: 90.0,
            critical_commit_percent: 97.0,
            elevated_disk_free_gib: 50.0,
            critical_disk_free_gib: 15.0,
            elevated_disk_free_percent: 15.0,
            critical_disk_free_percent: 5.0,
            sustain: Duration::from_secs(3 * 60),
            recover: Duration::from_secs(5 * 60),
            critical_recover: Duration::from_secs(90),
            hard_admission_enabled: false,
        }
    }
}

/// v1 PRESSURE_SAMPLE_INTERVAL_MS.
pub const SAMPLE_INTERVAL: Duration = Duration::from_secs(30);
/// v1 PRESSURE_GAP_MS = 3 intervals: after a longer gap rising or falling is seen again.
const GAP_FACTOR: u32 = 3;
/// A level is left only once its readings fall this far below the thresholds that raised it.
const EXIT_RATIO: f64 = 0.8;
const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
const MIB: f64 = 1024.0 * 1024.0;
const STALL_WINDOW: Duration = Duration::from_secs(10 * 60);
const REPEATED_STALLS: usize = 3;
const REPEATED_CRITICAL_STALLS: usize = 2;
const SEVERE_STALL_FACTOR: u64 = 3;

/// One reading of this machine (v1 PressureSample). None: the platform did not report it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sample {
    pub load_per_core: Option<f64>,
    /// Whole-host CPU busy, 0 to 1.
    pub cpu_utilization: Option<f64>,
    /// Available memory as a share of the total (macOS: what Activity Monitor leaves out of Memory
    /// Used; Linux: MemAvailable). Judges memory only where the kernel gives no pressure level.
    pub memory_free_ratio: Option<f64>,
    /// The bytes behind memory_free_ratio, for this machine's fleet sample (lane R-E).
    pub memory_available_bytes: Option<u64>,
    pub memory_total_bytes: Option<u64>,
    pub disk_available_bytes: Option<u64>,
    pub disk_total_bytes: Option<u64>,
    /// The longest host runtime stall since the previous sample.
    pub event_loop_delay_ms: Option<u64>,
    /// The reading came from a Mac (its VM counters were read): memory is judged by the kernel's
    /// level and swap traffic only, even when the level itself could not be read.
    pub macos: bool,
    /// macOS: the kernel's memory pressure level.
    pub kernel_memory_pressure: Option<KernelPressure>,
    /// macOS: bytes per second written to and read back from swap since the previous sample.
    pub swap_bytes_per_sec: Option<f64>,
    /// Linux: memory pressure stall information.
    pub memory_psi: Option<Psi>,
    /// Linux: CPU pressure stall information (`/proc/pressure/cpu` and cgroup v2 `cpu.pressure`).
    pub cpu_psi: Option<CpuPsi>,
    /// Windows: its low-memory event (LowMemoryResourceNotification) is signalled.
    pub low_memory: Option<bool>,
    /// Windows: the commit charge as a share of the commit limit, 0 to 1.
    pub commit_ratio: Option<f64>,
    pub thermal_critical: Option<bool>,
}

impl Sample {
    /// One sample from a machine reading; the swap traffic comes from the previous reading's
    /// counters ([goat2_fleet::memory::swap_rate]).
    pub fn from_reading(reading: &goat2_fleet::Reading, swap_bytes_per_sec: Option<f64>) -> Self {
        // Inside a limited cgroup the free ratio judged is the machine's MemAvailable (see
        // goat2_fleet::Reading::machine_memory); the capped bytes are what people see.
        let memory_free_ratio = match reading.machine_memory {
            Some((available, total)) if total > 0 => {
                Some(available.min(total) as f64 / total as f64)
            }
            _ => reading.memory_free_ratio(),
        };
        Sample {
            load_per_core: reading.load_per_core,
            cpu_utilization: reading.cpu_utilization,
            memory_free_ratio,
            memory_available_bytes: reading.memory_available_bytes,
            memory_total_bytes: reading.memory_total_bytes,
            disk_available_bytes: reading.disk_available_bytes,
            disk_total_bytes: reading.disk_total_bytes,
            event_loop_delay_ms: None,
            macos: reading.mac_vm.is_some(),
            kernel_memory_pressure: reading.kernel_memory_pressure,
            swap_bytes_per_sec,
            memory_psi: reading.memory_psi,
            cpu_psi: reading.cpu_psi,
            low_memory: reading.low_memory,
            commit_ratio: reading.commit_ratio,
            thermal_critical: None,
        }
    }

    /// Construct a [`Sample`] directly from an injectable Linux procfs / cgroup v2 reader.
    pub fn from_linux_reader(reader: &dyn LinuxPressureReader) -> Option<Self> {
        let reading = read_linux_pressure(reader)?.to_fleet_reading();
        Some(Self::from_reading(&reading, None))
    }

    /// This reading as goat2-fleet's machine reading (fleet sample, lane R-E).
    pub fn reading(&self) -> goat2_fleet::Reading {
        goat2_fleet::Reading {
            load_per_core: self.load_per_core,
            cpu_utilization: self.cpu_utilization,
            memory_available_bytes: self.memory_available_bytes,
            memory_total_bytes: self.memory_total_bytes,
            disk_available_bytes: self.disk_available_bytes,
            disk_total_bytes: self.disk_total_bytes,
            kernel_memory_pressure: self.kernel_memory_pressure,
            mac_vm: None,
            memory_psi: self.memory_psi,
            cpu_psi: self.cpu_psi,
            low_memory: self.low_memory,
            commit_ratio: self.commit_ratio,
            machine_memory: None,
        }
    }

    fn disk_only(&self) -> Sample {
        Sample {
            disk_available_bytes: self.disk_available_bytes,
            disk_total_bytes: self.disk_total_bytes,
            ..Sample::default()
        }
    }

    fn non_disk(&self) -> Sample {
        Sample {
            disk_available_bytes: None,
            disk_total_bytes: None,
            ..self.clone()
        }
    }
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

/// Shortest decimal form, as JavaScript prints these numbers (3, not 3.0).
fn num(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{}", v as i64)
    } else {
        format!("{v}")
    }
}

fn disk_threshold_bytes(total: Option<u64>, gib: f64, percent: f64) -> f64 {
    let absolute = gib * GIB;
    match total {
        Some(t) if t > 0 => absolute.min(t as f64 * percent / 100.0),
        _ => absolute,
    }
}

fn reason(signal: Signal, level: Level, message: String) -> Reason {
    Reason {
        signal,
        level,
        message,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum HardSource {
    Kernel,
    Swap,
    Available,
    Psi,
    LowMemory,
    Commit,
    Disk,
    Thermal,
}

#[derive(Debug, Clone, PartialEq)]
struct HardEvidence {
    healthy_since: Option<SystemTime>,
    reason: Reason,
}

// None means the source was not observed. Intermediate readings reset recovery too.
fn hard_readings(sample: &Sample, s: &Settings) -> Vec<(HardSource, Option<bool>, Option<bool>)> {
    let high = |v: Option<f64>, t: f64| {
        v.filter(|v| v.is_finite())
            .filter(|_| t > 0.0)
            .map(|v| (v >= t, v < t * EXIT_RATIO))
    };
    let low = |v: Option<f64>, t: f64| {
        v.filter(|v| v.is_finite())
            .map(|v| (v <= t, v > t / EXIT_RATIO))
    };
    let pairs = [
        (
            HardSource::Kernel,
            sample
                .kernel_memory_pressure
                .map(|v| (v == KernelPressure::Critical, v == KernelPressure::Normal)),
        ),
        (
            HardSource::Swap,
            high(
                sample.swap_bytes_per_sec.map(|v| v / MIB),
                s.critical_swap_mib_per_sec,
            ),
        ),
        (
            HardSource::Available,
            if sample.macos || sample.kernel_memory_pressure.is_some() {
                None
            } else {
                low(
                    sample.memory_free_ratio.map(|v| v * 100.0),
                    s.critical_memory_free_percent,
                )
            },
        ),
        (
            HardSource::Psi,
            high(
                sample.memory_psi.map(|v| v.full_avg10),
                s.critical_memory_psi_full_percent,
            ),
        ),
        (HardSource::LowMemory, sample.low_memory.map(|v| (v, !v))),
        (
            HardSource::Commit,
            high(
                sample.commit_ratio.map(|v| v * 100.0),
                s.critical_commit_percent,
            ),
        ),
        (
            HardSource::Disk,
            sample.disk_available_bytes.map(|v| {
                let t = disk_threshold_bytes(
                    sample.disk_total_bytes.filter(|t| *t > 0),
                    s.critical_disk_free_gib,
                    s.critical_disk_free_percent,
                );
                ((v as f64) <= t, (v as f64) > t / EXIT_RATIO)
            }),
        ),
        (
            HardSource::Thermal,
            sample.thermal_critical.map(|v| (v, !v)),
        ),
    ];
    pairs
        .into_iter()
        .map(|(key, v)| (key, v.map(|p| p.0), v.map(|p| p.1)))
        .collect()
}

fn hard_reason(source: HardSource, sample: &Sample, s: &Settings) -> Reason {
    let mut only = Sample::default();
    match source {
        HardSource::Kernel => {
            only.macos = true;
            only.kernel_memory_pressure = sample.kernel_memory_pressure;
        }
        HardSource::Swap => {
            only.macos = true;
            only.swap_bytes_per_sec = sample.swap_bytes_per_sec;
        }
        HardSource::Available => only.memory_free_ratio = sample.memory_free_ratio,
        HardSource::Psi => only.memory_psi = sample.memory_psi,
        HardSource::LowMemory => only.low_memory = sample.low_memory,
        HardSource::Commit => only.commit_ratio = sample.commit_ratio,
        HardSource::Disk => {
            only.disk_available_bytes = sample.disk_available_bytes;
            only.disk_total_bytes = sample.disk_total_bytes;
        }
        HardSource::Thermal => {
            return reason(
                Signal::Thermal,
                Level::Critical,
                "thermal pressure critical".to_owned(),
            );
        }
    }
    classify(&only, s, 1.0)
        .1
        .into_iter()
        .find(|r| r.level == Level::Critical)
        .unwrap_or_else(|| fallback_hard_reason(source))
}

fn fallback_hard_reason(source: HardSource) -> Reason {
    match source {
        HardSource::Kernel => reason(
            Signal::Memory,
            Level::Critical,
            "kernel memory pressure critical".to_owned(),
        ),
        HardSource::Swap => reason(
            Signal::Memory,
            Level::Critical,
            "swap pressure critical".to_owned(),
        ),
        HardSource::Available => reason(
            Signal::Memory,
            Level::Critical,
            "available memory critical".to_owned(),
        ),
        HardSource::Psi => reason(
            Signal::Memory,
            Level::Critical,
            "memory PSI critical".to_owned(),
        ),
        HardSource::LowMemory => reason(
            Signal::Memory,
            Level::Critical,
            "low-memory condition critical".to_owned(),
        ),
        HardSource::Commit => reason(
            Signal::Memory,
            Level::Critical,
            "memory commit charge critical".to_owned(),
        ),
        HardSource::Disk => reason(
            Signal::Disk,
            Level::Critical,
            "disk free space critical".to_owned(),
        ),
        HardSource::Thermal => reason(
            Signal::Thermal,
            Level::Critical,
            "thermal pressure critical".to_owned(),
        ),
    }
}

/// v1 classify: the level one sample's machine readings show. A scale below 1 loosens every
/// threshold, so a level stands until readings fall clear of where they rose.
pub fn classify(sample: &Sample, s: &Settings, scale: f64) -> (Level, Vec<Reason>) {
    let mut reasons = Vec::new();
    if let Some(v) = sample.load_per_core {
        let describe = |t: f64| format!("load {} per core (threshold {})", num(round1(v)), num(t));
        if v >= s.critical_load_per_core * scale {
            reasons.push(reason(
                Signal::Load,
                Level::Critical,
                describe(s.critical_load_per_core),
            ));
        } else if v >= s.elevated_load_per_core * scale {
            reasons.push(reason(
                Signal::Load,
                Level::Elevated,
                describe(s.elevated_load_per_core),
            ));
        }
    }
    if let Some(cpu) = sample.cpu_utilization {
        let v = cpu * 100.0;
        if v >= s.elevated_cpu_percent * scale {
            let message = format!(
                "CPU {}% (threshold {}%)",
                v.round() as i64,
                num(s.elevated_cpu_percent)
            );
            reasons.push(reason(Signal::Cpu, Level::Elevated, message));
        }
    }
    if let Some(psi) = sample.cpu_psi {
        let reached = |v: f64, t: f64| t > 0.0 && v.is_finite() && v >= t * scale;
        if reached(psi.some_avg10, s.critical_cpu_psi_some_percent) {
            let m = format!(
                "CPU stalls work {}% of the last 10 s (threshold {}%)",
                num(round1(psi.some_avg10)),
                num(s.critical_cpu_psi_some_percent)
            );
            reasons.push(reason(Signal::Cpu, Level::Critical, m));
        } else if reached(psi.some_avg60, s.elevated_cpu_psi_some_percent) {
            let m = format!(
                "CPU stalls work {}% of the last minute (threshold {}%)",
                num(round1(psi.some_avg60)),
                num(s.elevated_cpu_psi_some_percent)
            );
            reasons.push(reason(Signal::Cpu, Level::Elevated, m));
        }
    }
    if sample.macos || sample.kernel_memory_pressure.is_some() {
        // macOS: the kernel's own level (Activity Monitor's yellow and red) and swap traffic. Free
        // pages are no sign of trouble there: file cache and compressed memory fill them on purpose.
        match sample.kernel_memory_pressure {
            Some(KernelPressure::Critical) => reasons.push(reason(
                Signal::Memory,
                Level::Critical,
                "macOS memory pressure critical".to_owned(),
            )),
            Some(KernelPressure::Warn) => reasons.push(reason(
                Signal::Memory,
                Level::Elevated,
                "macOS memory pressure warn".to_owned(),
            )),
            Some(KernelPressure::Normal) | None => {}
        }
        if let Some(rate) = sample.swap_bytes_per_sec.filter(|r| r.is_finite()) {
            let v = rate / MIB;
            let describe = |t: f64| {
                format!(
                    "swapping {} MiB/s (threshold {} MiB/s)",
                    num(round1(v)),
                    num(t)
                )
            };
            let reached = |t: f64| t > 0.0 && v >= t * scale;
            if reached(s.critical_swap_mib_per_sec) {
                let m = describe(s.critical_swap_mib_per_sec);
                reasons.push(reason(Signal::Memory, Level::Critical, m));
            } else if reached(s.elevated_swap_mib_per_sec) {
                let m = describe(s.elevated_swap_mib_per_sec);
                reasons.push(reason(Signal::Memory, Level::Elevated, m));
            }
        }
    } else if let Some(ratio) = sample.memory_free_ratio {
        let v = ratio * 100.0;
        let describe =
            |t: f64| format!("memory {}% free (threshold {}%)", v.round() as i64, num(t));
        if v <= s.critical_memory_free_percent / scale {
            reasons.push(reason(
                Signal::Memory,
                Level::Critical,
                describe(s.critical_memory_free_percent),
            ));
        } else if v <= s.elevated_memory_free_percent / scale {
            reasons.push(reason(
                Signal::Memory,
                Level::Elevated,
                describe(s.elevated_memory_free_percent),
            ));
        }
    }
    if let Some(psi) = sample.memory_psi {
        let reached = |v: f64, t: f64| t > 0.0 && v.is_finite() && v >= t * scale;
        if reached(psi.full_avg10, s.critical_memory_psi_full_percent) {
            let m = format!(
                "memory stalls all work {}% of the last 10 s (threshold {}%)",
                num(round1(psi.full_avg10)),
                num(s.critical_memory_psi_full_percent)
            );
            reasons.push(reason(Signal::Memory, Level::Critical, m));
        } else if reached(psi.some_avg60, s.elevated_memory_psi_some_percent) {
            let m = format!(
                "memory stalls work {}% of the last minute (threshold {}%)",
                num(round1(psi.some_avg60)),
                num(s.elevated_memory_psi_some_percent)
            );
            reasons.push(reason(Signal::Memory, Level::Elevated, m));
        }
    }
    if sample.low_memory == Some(true) {
        reasons.push(reason(
            Signal::Memory,
            Level::Critical,
            "Windows reports low memory".to_owned(),
        ));
    }
    if let Some(ratio) = sample.commit_ratio.filter(|r| r.is_finite()) {
        let v = ratio * 100.0;
        let reached = |t: f64| t > 0.0 && v >= t * scale;
        let describe = |t: f64| {
            format!(
                "memory commit {}% of its limit (threshold {}%)",
                v.round() as i64,
                num(t)
            )
        };
        if reached(s.critical_commit_percent) {
            let m = describe(s.critical_commit_percent);
            reasons.push(reason(Signal::Memory, Level::Critical, m));
        } else if reached(s.elevated_commit_percent) {
            let m = describe(s.elevated_commit_percent);
            reasons.push(reason(Signal::Memory, Level::Elevated, m));
        }
    }
    if let Some(free) = sample.disk_available_bytes {
        let total = sample.disk_total_bytes.filter(|t| *t > 0);
        let free_f = free as f64;
        let reached =
            |gib: f64, percent: f64| free_f <= disk_threshold_bytes(total, gib, percent) / scale;
        let describe = |gib: f64, percent: f64| {
            let mut m = format!("disk {} GiB free", num(round1(free_f / GIB)));
            if let Some(t) = total {
                m.push_str(&format!(
                    " ({}%)",
                    (free_f / t as f64 * 100.0).round() as i64
                ));
            }
            m.push_str(&format!(", under {} GiB", num(gib)));
            if total.is_some() {
                m.push_str(&format!(" and {}%", num(percent)));
            }
            m
        };
        if reached(s.critical_disk_free_gib, s.critical_disk_free_percent) {
            let m = describe(s.critical_disk_free_gib, s.critical_disk_free_percent);
            reasons.push(reason(Signal::Disk, Level::Critical, m));
        } else if reached(s.elevated_disk_free_gib, s.elevated_disk_free_percent) {
            let m = describe(s.elevated_disk_free_gib, s.elevated_disk_free_percent);
            reasons.push(reason(Signal::Disk, Level::Elevated, m));
        }
    }
    let level = reasons.iter().map(|r| r.level).max().unwrap_or(Level::Ok);
    (level, reasons)
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Stall {
    at: SystemTime,
    ms: u64,
}

fn seconds(ms: u64) -> String {
    format!("{} s", num(round1(ms as f64 / 1000.0)))
}

/// v1 stallPressure: one stall alone is never news.
fn stall_pressure(stalls: &[Stall], s: &Settings) -> (Level, Option<Reason>) {
    let critical = s.critical_event_loop_delay_ms;
    let longest = stalls.iter().map(|x| x.ms).max().unwrap_or(0);
    let window = format!("{} min", STALL_WINDOW.as_secs() / 60);
    let repeated = |count: usize, threshold: u64| {
        format!(
            "GOAT server stalled {count} times over {} in {window} (longest {})",
            seconds(threshold),
            seconds(longest)
        )
    };
    if longest >= critical * SEVERE_STALL_FACTOR {
        let m = format!(
            "GOAT server stalled {} (threshold {})",
            seconds(longest),
            seconds(critical * SEVERE_STALL_FACTOR)
        );
        return (
            Level::Critical,
            Some(reason(Signal::EventLoop, Level::Critical, m)),
        );
    }
    let long = stalls.iter().filter(|x| x.ms >= critical).count();
    if long >= REPEATED_CRITICAL_STALLS {
        let m = repeated(long, critical);
        return (
            Level::Critical,
            Some(reason(Signal::EventLoop, Level::Critical, m)),
        );
    }
    let noticeable = stalls.iter().filter(|x| x.ms >= critical / 2).count();
    if noticeable >= REPEATED_STALLS {
        let m = repeated(noticeable, critical / 2);
        return (
            Level::Elevated,
            Some(reason(Signal::EventLoop, Level::Elevated, m)),
        );
    }
    (Level::Ok, None)
}

#[cfg(test)]
#[path = "pressure_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "pressure_linux_tests.rs"]
mod pressure_linux_tests;

#[cfg(test)]
mod hard_reason_fallback_tests {
    use super::*;

    #[test]
    fn hard_reason_falls_back_without_panicking_for_every_source() {
        let sample = Sample::default();
        let settings = Settings::default();
        let cases = [
            (HardSource::Kernel, Signal::Memory),
            (HardSource::Swap, Signal::Memory),
            (HardSource::Available, Signal::Memory),
            (HardSource::Psi, Signal::Memory),
            (HardSource::LowMemory, Signal::Memory),
            (HardSource::Commit, Signal::Memory),
            (HardSource::Disk, Signal::Disk),
            (HardSource::Thermal, Signal::Thermal),
        ];
        for (source, expected_signal) in cases {
            let r = hard_reason(source, &sample, &settings);
            assert_eq!(r.level, Level::Critical);
            assert_eq!(r.signal, expected_signal);
            assert!(!r.message.is_empty());
        }
    }
}
