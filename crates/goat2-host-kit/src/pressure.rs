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

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

pub use goat2_fleet::linux_pressure::{
    FixtureLinuxPressureReader, FsLinuxPressureReader, LinuxPressureReader, LinuxPressureReading,
    read_linux_pressure,
};
pub use goat2_fleet::memory::{CpuPsi, KernelPressure, Psi};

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
        .expect("critical source has a reason")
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

/// v1 PressureState: the held level plus how long each nearby level has been shown.
#[derive(Debug, Clone, PartialEq)]
pub struct State {
    pub level: Level,
    pub since: SystemTime,
    pub reasons: Vec<Reason>,
    pub load_per_core: Option<f64>,
    at_least_elevated: Option<SystemTime>,
    at_least_critical: Option<SystemTime>,
    at_most_ok: Option<SystemTime>,
    at_most_elevated: Option<SystemTime>,
    stalls: Vec<Stall>,
    hard: BTreeMap<HardSource, HardEvidence>,
    hard_since: Option<SystemTime>,
}

impl State {
    pub fn new(now: SystemTime) -> Self {
        Self {
            level: Level::Ok,
            since: now,
            reasons: Vec::new(),
            load_per_core: None,
            at_least_elevated: None,
            at_least_critical: None,
            at_most_ok: None,
            at_most_elevated: None,
            stalls: Vec::new(),
            hard: BTreeMap::new(),
            hard_since: None,
        }
    }

    /// v1 restartEvidence: after a gap in readings the level stands, but rising or falling has
    /// to be seen again.
    fn restart_evidence(&mut self) {
        self.at_least_elevated = None;
        self.at_least_critical = None;
        self.at_most_ok = None;
        self.at_most_elevated = None;
        self.stalls.clear();
        self.restart_hard_recovery();
    }

    fn restart_hard_recovery(&mut self) {
        for evidence in self.hard.values_mut() {
            evidence.healthy_since = None;
        }
    }

    /// The longest stall in the window, in ms (v1 toHostPressure eventLoopDelayMs).
    pub fn event_loop_delay_ms(&self) -> Option<u64> {
        self.stalls.iter().map(|x| x.ms).max().filter(|ms| *ms > 0)
    }

    /// Elevated readings rise after sustain; critical readings and qualifying stalls rise at once.
    /// Hard sources recover independently from the soft level.
    pub fn step(&mut self, sample: &Sample, s: &Settings, now: SystemTime) {
        if !s.hard_admission_enabled {
            self.hard.clear();
            self.hard_since = None;
        }
        for (source, critical, healthy) in if s.hard_admission_enabled {
            hard_readings(sample, s)
        } else {
            Vec::new()
        } {
            if critical == Some(true) {
                self.hard_since.get_or_insert(now);
                let why = hard_reason(source, sample, s);
                let evidence = self.hard.entry(source).or_insert_with(|| HardEvidence {
                    healthy_since: None,
                    reason: why.clone(),
                });
                evidence.reason = why;
                evidence.healthy_since = None;
            } else if let Some(evidence) = self.hard.get_mut(&source) {
                if healthy == Some(true) {
                    let start = *evidence.healthy_since.get_or_insert(now);
                    if now
                        .duration_since(start)
                        .is_ok_and(|d| d >= s.critical_recover)
                    {
                        self.hard.remove(&source);
                    }
                } else {
                    evidence.healthy_since = None;
                }
            }
        }
        if self.hard.is_empty() {
            self.hard_since = None;
        }
        let soft = |scale| {
            let (_, mut reasons) = classify(sample, s, scale);
            if s.hard_admission_enabled {
                reasons.retain(|r| {
                    r.level != Level::Critical
                        || r.signal == Signal::Load
                        || r.signal == Signal::Cpu
                });
            }
            (
                reasons.iter().map(|r| r.level).max().unwrap_or(Level::Ok),
                reasons,
            )
        };
        let (enter, enter_reasons) = soft(1.0);
        let (stay, stay_reasons) = soft(EXIT_RATIO);
        self.stalls
            .retain(|x| now.duration_since(x.at).unwrap_or_default() < STALL_WINDOW);
        if let Some(ms) = sample.event_loop_delay_ms.filter(|ms| *ms > 0) {
            self.stalls.push(Stall { at: now, ms });
        }
        let (stall, stall_reason) = stall_pressure(&self.stalls, s);
        let clear = stay.max(stall);
        let since = |cur: Option<SystemTime>, holds: bool| holds.then(|| cur.unwrap_or(now));
        self.at_least_elevated = since(self.at_least_elevated, enter >= Level::Elevated);
        self.at_least_critical = since(self.at_least_critical, enter >= Level::Critical);
        self.at_most_ok = since(self.at_most_ok, clear == Level::Ok);
        self.at_most_elevated = since(self.at_most_elevated, clear <= Level::Elevated);
        let held = |start: Option<SystemTime>, d: Duration| {
            start.is_some_and(|t| now.duration_since(t).unwrap_or_default() >= d)
        };
        let risen = stall.max(
            if (s.hard_admission_enabled && enter == Level::Critical)
                || (!s.hard_admission_enabled && held(self.at_least_critical, s.sustain))
            {
                Level::Critical
            } else if held(self.at_least_elevated, s.sustain) {
                Level::Elevated
            } else {
                Level::Ok
            },
        );
        let before = self.level;
        if risen > self.level {
            self.level = risen;
        } else if self.level == Level::Critical && held(self.at_most_ok, s.recover) {
            self.level = Level::Ok;
        } else if self.level == Level::Critical && held(self.at_most_elevated, s.recover) {
            self.level = Level::Elevated;
        } else if self.level == Level::Elevated && held(self.at_most_ok, s.recover) {
            self.level = Level::Ok;
        }
        let mut current = if enter_reasons.is_empty() {
            stay_reasons
        } else {
            enter_reasons
        };
        current.extend(stall_reason);
        if self.level != before {
            self.since = now;
        }
        if self.level == Level::Ok {
            self.reasons.clear();
        } else if !current.is_empty() {
            self.reasons = current;
        }
        self.load_per_core = sample.load_per_core;
    }
}

/// What the host shows about its pressure: v1 HostPressure and HostDiskPressure (minus the disk
/// path, which stays off frames).
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    /// Every signal, disk included (v1 combineHostPressure): the level admission reads.
    pub level: Level,
    pub hard_hold: bool,
    pub since: SystemTime,
    pub reasons: Vec<Reason>,
    pub load_per_core: Option<f64>,
    pub event_loop_delay_ms: Option<u64>,
    pub disk_level: Level,
    pub disk_since: SystemTime,
    pub disk_available_bytes: Option<u64>,
    pub disk_total_bytes: Option<u64>,
}

impl Snapshot {
    pub fn quiet(now: SystemTime) -> Self {
        Self {
            level: Level::Ok,
            hard_hold: false,
            since: now,
            reasons: Vec::new(),
            load_per_core: None,
            event_loop_delay_ms: None,
            disk_level: Level::Ok,
            disk_since: now,
            disk_available_bytes: None,
            disk_total_bytes: None,
        }
    }

    /// One line for logs and the queued-run reason: "This Mac is busy: <reasons>".
    pub fn busy_message(&self) -> String {
        let reasons: Vec<&str> = self.reasons.iter().map(|r| r.message.as_str()).collect();
        if reasons.is_empty() {
            "This Mac is busy".to_owned()
        } else {
            format!("This Mac is busy: {}", reasons.join("; "))
        }
    }

    /// Lane C's HostPressure and HostDiskPressure (v1 shapes, no disk path). A platform that
    /// cannot read its disk reports 0 bytes of 0.
    pub fn to_contract(
        &self,
    ) -> (
        goat2_contracts::HostPressure,
        goat2_contracts::HostDiskPressure,
    ) {
        use goat2_contracts::{
            HostPressureLevel as L, HostPressureReasonLevel as R, HostPressureSignal as S,
        };
        let level = |l: Level| match l {
            Level::Ok => L::Ok,
            Level::Elevated => L::Elevated,
            Level::Critical => L::Critical,
        };
        let rfc3339 = |t: SystemTime| {
            chrono::DateTime::<chrono::Utc>::from(t)
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
        };
        let reasons = self
            .reasons
            .iter()
            .take(16)
            .map(|r| goat2_contracts::HostPressureReason {
                signal: match r.signal {
                    Signal::Load => S::Load,
                    Signal::Cpu => S::Cpu,
                    Signal::Memory => S::Memory,
                    Signal::Disk => S::Disk,
                    Signal::EventLoop => S::EventLoop,
                    Signal::Thermal => S::Thermal,
                },
                level: if r.level == Level::Critical {
                    R::Critical
                } else {
                    R::Elevated
                },
                message: r.message.chars().take(500).collect(),
            })
            .collect();
        (
            goat2_contracts::HostPressure {
                level: level(self.level),
                hard_hold: self.hard_hold.then_some(true),
                since: rfc3339(self.since),
                reasons,
                load_per_core: self.load_per_core.filter(|v| v.is_finite() && *v >= 0.0),
                event_loop_delay_ms: self
                    .event_loop_delay_ms
                    .map(|ms| u32::try_from(ms).unwrap_or(u32::MAX)),
            },
            goat2_contracts::HostDiskPressure {
                level: level(self.disk_level),
                since: rfc3339(self.disk_since),
                available_bytes: self.disk_available_bytes.unwrap_or(0),
                total_bytes: self.disk_total_bytes.unwrap_or(0),
            },
        )
    }
}

/// Reads one sample of this machine. Blocking (CPU needs a short interval).
pub trait Sampler: Send + Sync + std::fmt::Debug {
    fn sample(&self) -> Sample;
    fn sample_resources(&self) -> Sample {
        self.sample()
    }
}

use crate::low_memory_watchdog::{
    WatchdogConfig, WatchdogHook, WatchdogState, WatchdogStatus, WatchdogTrigger,
};

/// The two v1 pressure states (every signal but the disk, and the disk alone) and the time of
/// the last reading.
#[derive(Debug)]
pub struct Monitor {
    settings: Settings,
    inner: Mutex<MonitorState>,
}

#[derive(Debug)]
struct MonitorState {
    non_disk: State,
    legacy_disk: Option<DiskState>,
    disks: BTreeMap<PathBuf, DiskState>,
    last_resources: Option<SystemTime>,
    created: SystemTime,
    watchdog: WatchdogState,
    watchdog_hook: Option<WatchdogHook>,
}

#[derive(Debug)]
struct DiskState {
    state: State,
    last: Option<SystemTime>,
    available: Option<u64>,
    total: Option<u64>,
}

impl DiskState {
    fn new(now: SystemTime) -> Self {
        Self {
            state: State::new(now),
            last: None,
            available: None,
            total: None,
        }
    }
}

impl Monitor {
    pub fn new(settings: Settings, now: SystemTime) -> Self {
        Self::new_with_watchdog(settings, now, WatchdogConfig::from_env())
    }

    pub fn new_with_watchdog(
        settings: Settings,
        now: SystemTime,
        watchdog: WatchdogConfig,
    ) -> Self {
        Self {
            settings,
            inner: Mutex::new(MonitorState {
                non_disk: State::new(now),
                legacy_disk: None,
                disks: BTreeMap::new(),
                last_resources: None,
                created: now,
                watchdog: WatchdogState::new(watchdog),
                watchdog_hook: None,
            }),
        }
    }

    /// Install an optional hook executed strictly after releasing `Monitor`'s mutex when the
    /// H-23 low-memory watchdog triggers.
    pub fn set_watchdog_hook(&self, hook: WatchdogHook) {
        self.inner
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .watchdog_hook = Some(hook);
    }

    pub fn watchdog_status(&self) -> WatchdogStatus {
        self.inner
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .watchdog
            .status()
    }

    /// Feed one sample; the interval is how often samples are meant to come.
    pub fn feed(&self, sample: &Sample, interval: Duration, now: SystemTime) -> Snapshot {
        let (snap, trigger, hook) = {
            let mut st = self.inner.lock().expect("pressure");
            let trigger = self.step_resources(&mut st, sample, interval, now);
            self.step_disk(
                st.legacy_disk.get_or_insert_with(|| DiskState::new(now)),
                sample,
                interval,
                now,
            );
            let hook = trigger.as_ref().and_then(|_| st.watchdog_hook.clone());
            (self.snapshot_of(&st), trigger, hook)
        };
        if let Some(trigger) = trigger {
            Self::run_watchdog_reclaim(&trigger, hook.as_ref());
        }
        snap
    }

    pub fn feed_resources(&self, sample: &Sample, interval: Duration, now: SystemTime) -> Snapshot {
        let (snap, trigger, hook) = {
            let mut st = self.inner.lock().expect("pressure");
            let trigger = self.step_resources(&mut st, sample, interval, now);
            let hook = trigger.as_ref().and_then(|_| st.watchdog_hook.clone());
            (self.snapshot_of(&st), trigger, hook)
        };
        if let Some(trigger) = trigger {
            Self::run_watchdog_reclaim(&trigger, hook.as_ref());
        }
        snap
    }

    fn run_watchdog_reclaim(trigger: &WatchdogTrigger, hook: Option<&WatchdogHook>) {
        crate::heap::release_free_heap();
        tracing::warn!(
            severity = ?trigger.severity,
            reason = trigger.reason,
            trigger_count = trigger.trigger_count,
            memory_free_ratio = trigger.memory_free_ratio,
            memory_available_bytes = trigger.memory_available_bytes,
            "H-23 low-memory watchdog triggered; released free heap"
        );
        if let Some(hook) = hook {
            hook.invoke(trigger);
        }
    }

    pub fn feed_disk_at(
        &self,
        sample: &Sample,
        volume: &Path,
        interval: Duration,
        now: SystemTime,
    ) -> Snapshot {
        let mut st = self.inner.lock().expect("pressure");
        let disk = st
            .disks
            .entry(volume.to_path_buf())
            .or_insert_with(|| DiskState::new(now));
        self.step_disk(disk, sample, interval, now);
        self.snapshot_of(&st)
    }

    /// Forget a service-evicted volume only when it holds no pressure.
    pub fn forget_disk_volume(&self, volume: &Path) -> bool {
        let mut st = self.inner.lock().expect("pressure");
        if st.disks.get(volume).is_some_and(|disk| {
            let sample = Sample {
                disk_available_bytes: disk.available,
                disk_total_bytes: disk.total,
                ..Sample::default()
            };
            disk.state.level == Level::Ok
                && disk.state.hard.is_empty()
                && disk.last.is_some()
                && disk.available.is_some()
                && classify(&sample, &self.settings, 1.0).0 == Level::Ok
        }) {
            st.disks.remove(volume);
            true
        } else {
            false
        }
    }

    fn step_resources(
        &self,
        st: &mut MonitorState,
        sample: &Sample,
        interval: Duration,
        now: SystemTime,
    ) -> Option<WatchdogTrigger> {
        if stale(st.last_resources, interval, now) {
            st.non_disk.restart_evidence();
        } else if missed_hard_sample(
            st.last_resources,
            interval,
            self.settings.critical_recover,
            now,
        ) {
            st.non_disk.restart_hard_recovery();
        }
        st.last_resources = Some(now);
        st.non_disk.step(&sample.non_disk(), &self.settings, now);
        st.watchdog.evaluate(sample, now)
    }

    fn step_disk(&self, st: &mut DiskState, sample: &Sample, interval: Duration, now: SystemTime) {
        if stale(st.last, interval, now) {
            st.state.restart_evidence();
        } else if missed_hard_sample(st.last, interval, self.settings.critical_recover, now) {
            st.state.restart_hard_recovery();
        }
        if let Some(available) = sample.disk_available_bytes {
            st.last = Some(now);
            st.state.step(&sample.disk_only(), &self.settings, now);
            st.available = Some(available);
            st.total = sample.disk_total_bytes.filter(|total| *total > 0);
        } else {
            st.state.restart_evidence();
            st.last = None;
        }
    }

    pub fn snapshot(&self) -> Snapshot {
        self.snapshot_of(&self.inner.lock().expect("pressure"))
    }

    /// Whether recent stalls can still combine with future stalls in the window.
    pub fn has_pending_stalls(&self, now: SystemTime) -> bool {
        let st = self.inner.lock().expect("pressure");
        let threshold = self.settings.critical_event_loop_delay_ms / 2;
        st.non_disk.stalls.iter().any(|stall| {
            stall.ms > 0
                && stall.ms >= threshold
                && now.duration_since(stall.at).unwrap_or_default() < STALL_WINDOW
        })
    }

    fn snapshot_of(&self, st: &MonitorState) -> Snapshot {
        let nd = &st.non_disk;
        let disk = st
            .legacy_disk
            .iter()
            .chain(st.disks.values())
            .max_by(|a, b| self.disk_order(a, b));
        let empty = State::new(st.created);
        let d = disk.map_or(&empty, |d| &d.state);
        let effective = |state: &State| {
            if state.hard.is_empty() {
                state.level
            } else {
                Level::Critical
            }
        };
        let effective_since = |state: &State| {
            state
                .hard_since
                .into_iter()
                .chain((state.level == Level::Critical).then_some(state.since))
                .min()
                .unwrap_or(state.since)
        };
        let nl = effective(nd);
        let dl = effective(d);
        let level = nl.max(dl);
        let since = if nl == dl {
            effective_since(nd).min(effective_since(d))
        } else if level == nl {
            effective_since(nd)
        } else {
            effective_since(d)
        };
        let mut reasons = Vec::new();
        for hard in nd.hard.values().chain(
            st.legacy_disk
                .iter()
                .chain(st.disks.values())
                .flat_map(|disk| disk.state.hard.values()),
        ) {
            let mut why = hard.reason.clone();
            why.message.push_str(&format!(
                "; runs resume after triggering resources are observed healthy for {} seconds",
                num(self.settings.critical_recover.as_secs_f64())
            ));
            reasons.push(why);
        }
        reasons.extend(nd.reasons.iter().cloned());
        reasons.extend(d.reasons.iter().cloned());
        Snapshot {
            level,
            hard_hold: !nd.hard.is_empty() || !d.hard.is_empty(),
            since,
            reasons,
            load_per_core: nd.load_per_core.map(|v| (v * 100.0).round() / 100.0),
            event_loop_delay_ms: nd.event_loop_delay_ms(),
            disk_level: dl,
            disk_since: effective_since(d),
            disk_available_bytes: disk.and_then(|d| d.available),
            disk_total_bytes: disk.and_then(|d| d.total),
        }
    }

    fn disk_order(&self, a: &DiskState, b: &DiskState) -> std::cmp::Ordering {
        let rank = |d: &DiskState| {
            let sample = Sample {
                disk_available_bytes: d.available,
                disk_total_bytes: d.total,
                ..Sample::default()
            };
            let measured = classify(&sample, &self.settings, 1.0).0;
            let (gib, percent) = if d.state.level.max(measured) == Level::Critical {
                (
                    self.settings.critical_disk_free_gib,
                    self.settings.critical_disk_free_percent,
                )
            } else {
                (
                    self.settings.elevated_disk_free_gib,
                    self.settings.elevated_disk_free_percent,
                )
            };
            let threshold = disk_threshold_bytes(d.total, gib, percent);
            let headroom = d
                .available
                .map(|v| {
                    if threshold > 0.0 {
                        v as f64 / threshold
                    } else {
                        f64::INFINITY
                    }
                })
                .unwrap_or(f64::INFINITY);
            (
                if d.state.hard.is_empty() {
                    d.state.level
                } else {
                    Level::Critical
                },
                measured,
                headroom,
            )
        };
        let (al, am, ah) = rank(a);
        let (bl, bm, bh) = rank(b);
        al.cmp(&bl)
            .then(am.cmp(&bm))
            .then_with(|| bh.total_cmp(&ah))
    }
}

fn stale(last: Option<SystemTime>, interval: Duration, now: SystemTime) -> bool {
    last.is_some_and(|last| {
        now.duration_since(last)
            .map_or(true, |elapsed| elapsed > interval * GAP_FACTOR)
    })
}

// A missing expected check breaks continuous hard recovery. An injected recovery shorter than
// the sampling interval intentionally needs only the next reading, so it retains legacy gap rules.
fn missed_hard_sample(
    last: Option<SystemTime>,
    interval: Duration,
    recover: Duration,
    now: SystemTime,
) -> bool {
    interval < recover
        && last.is_some_and(|last| {
            now.duration_since(last)
                .is_ok_and(|elapsed| elapsed >= interval.saturating_mul(2))
        })
}

/// This machine, read as v1's HostResources does (goat2_fleet::probe: one-minute load per logical
/// core, whole-host CPU busy over 200 ms, available memory, free space on the data folder's
/// volume), its memory pressure (macOS: the kernel's level and swap traffic since the previous
/// sample; Linux: PSI), and the host's own runtime stalls.
pub struct SystemSampler {
    data_dir: PathBuf,
    stall: Option<crate::stall::StallRecorder>,
    last: Mutex<Option<std::time::Instant>>,
    last_vm: Mutex<Option<(goat2_fleet::memory::MacVm, std::time::Instant)>>,
}

impl std::fmt::Debug for SystemSampler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SystemSampler").finish_non_exhaustive()
    }
}

impl SystemSampler {
    pub fn new(data_dir: PathBuf, stall: Option<crate::stall::StallRecorder>) -> Self {
        Self {
            data_dir,
            stall,
            last: Mutex::new(None),
            last_vm: Mutex::new(None),
        }
    }
}

impl Sampler for SystemSampler {
    fn sample(&self) -> Sample {
        let mut sample = self.sample_resources();
        if let Some((available, total)) = goat2_fleet::probe::read_disk(&self.data_dir) {
            sample.disk_available_bytes = Some(available);
            sample.disk_total_bytes = Some(total);
        }
        sample
    }

    fn sample_resources(&self) -> Sample {
        let reading = goat2_fleet::probe::read_resources();
        let now = std::time::Instant::now();
        let since = self.last.lock().expect("sampler").replace(now);
        let event_loop_delay_ms = match (&self.stall, since) {
            (Some(stall), Some(since)) => Some(stall.longest_event_loop_stall_ms_since(since)),
            _ => None,
        };
        let swap = reading.mac_vm.and_then(|vm| {
            let before = self.last_vm.lock().expect("sampler").replace((vm, now));
            before.and_then(|(prev, at)| {
                goat2_fleet::memory::swap_rate(&prev, &vm, now.duration_since(at))
            })
        });
        Sample {
            event_loop_delay_ms,
            thermal_critical: crate::thermal::critical(),
            ..Sample::from_reading(&reading, swap)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_fleet::probe::utilization;

    fn enabled_settings() -> Settings {
        Settings {
            hard_admission_enabled: true,
            ..Settings::default()
        }
    }

    #[test]
    fn default_mode_preserves_sustained_memory_critical() {
        let m = Monitor::new(Settings::default(), at(0));
        let bad = Sample {
            memory_free_ratio: Some(0.01),
            ..Sample::default()
        };
        let first = m.feed_resources(&bad, SAMPLE_INTERVAL, at(0));
        assert_eq!(first.level, Level::Ok);
        assert!(!first.hard_hold);
        for t in (30..180).step_by(30) {
            assert_eq!(
                m.feed_resources(&bad, SAMPLE_INTERVAL, at(t)).level,
                Level::Ok
            );
        }
        let sustained = m.feed_resources(&bad, SAMPLE_INTERVAL, at(180));
        assert_eq!(sustained.level, Level::Critical);
        assert!(!sustained.hard_hold);
        let thermal = Monitor::new(Settings::default(), at(0));
        let hot = Sample {
            thermal_critical: Some(true),
            ..Sample::default()
        };
        for t in (0..=210).step_by(30) {
            let snap = thermal.feed_resources(&hot, SAMPLE_INTERVAL, at(t));
            assert_eq!(snap.level, Level::Ok);
            assert!(!snap.hard_hold);
        }
    }

    #[test]
    fn contract_marks_only_hard_holds() {
        let off = Monitor::new(Settings::default(), at(0));
        let on = Monitor::new(enabled_settings(), at(0));
        let bad = Sample {
            memory_free_ratio: Some(0.01),
            ..Sample::default()
        };
        for t in (0..180).step_by(30) {
            off.feed_resources(&bad, SAMPLE_INTERVAL, at(t));
        }
        let soft = off.feed_resources(&bad, SAMPLE_INTERVAL, at(180));
        assert_eq!(soft.level, Level::Critical);
        let hard = on.feed_resources(&bad, SAMPLE_INTERVAL, at(0));
        for snapshot in [Snapshot::quiet(at(0)), soft] {
            let value = serde_json::to_value(snapshot.to_contract().0).unwrap();
            assert!(value.get("hardHold").is_none());
        }
        let value = serde_json::to_value(hard.to_contract().0).unwrap();
        assert_eq!(value["hardHold"], true);
        assert!(
            value["reasons"][0]["message"]
                .as_str()
                .unwrap()
                .contains("healthy for")
        );
    }

    #[test]
    fn enabled_hold_reports_cause_and_configured_recovery_first() {
        let settings = Settings {
            critical_recover: Duration::from_secs(42),
            ..enabled_settings()
        };
        let m = Monitor::new(settings, at(0));
        let bad = Sample {
            load_per_core: Some(4.0),
            memory_free_ratio: Some(0.01),
            ..Sample::default()
        };
        let snapshot = m.feed_resources(&bad, SAMPLE_INTERVAL, at(0));
        assert!(snapshot.hard_hold);
        assert_eq!(snapshot.level, Level::Critical);
        assert_eq!(snapshot.reasons[0].signal, Signal::Memory);
        assert!(snapshot.reasons[0].message.contains("memory 1% free"));
        assert!(snapshot.busy_message().contains("healthy for 42 seconds"));
        assert!(
            snapshot.to_contract().0.reasons[0]
                .message
                .contains("healthy for 42 seconds")
        );
    }

    #[test]
    fn default_load_and_disk_keep_legacy_sustain_and_recovery() {
        for bad in [
            loaded(4.0),
            Sample {
                disk_available_bytes: Some(10 << 30),
                ..Sample::default()
            },
        ] {
            let m = Monitor::new(Settings::default(), at(0));
            for t in (0..180).step_by(30) {
                let snap = m.feed(&bad, SAMPLE_INTERVAL, at(t));
                assert_eq!(snap.level, Level::Ok);
                assert!(!snap.hard_hold);
            }
            assert_eq!(
                m.feed(&bad, SAMPLE_INTERVAL, at(180)).level,
                Level::Critical
            );
            let good = Sample {
                load_per_core: Some(0.1),
                disk_available_bytes: Some(100 << 30),
                ..Sample::default()
            };
            for t in (210..510).step_by(30) {
                assert_eq!(m.feed(&good, SAMPLE_INTERVAL, at(t)).level, Level::Critical);
            }
            assert_eq!(m.feed(&good, SAMPLE_INTERVAL, at(510)).level, Level::Ok);
        }
    }

    #[test]
    fn missed_recovery_window_does_not_release_on_first_returning_sample() {
        let m = Monitor::new(enabled_settings(), at(0));
        let bad = Sample {
            memory_free_ratio: Some(0.01),
            ..Sample::default()
        };
        let good = Sample {
            memory_free_ratio: Some(0.5),
            ..Sample::default()
        };
        assert!(m.feed_resources(&bad, SAMPLE_INTERVAL, at(0)).hard_hold);
        assert!(m.feed_resources(&good, SAMPLE_INTERVAL, at(30)).hard_hold);
        assert!(m.feed_resources(&good, SAMPLE_INTERVAL, at(120)).hard_hold);
        for t in [150, 180] {
            assert!(m.feed_resources(&good, SAMPLE_INTERVAL, at(t)).hard_hold);
        }
        assert!(!m.feed_resources(&good, SAMPLE_INTERVAL, at(210)).hard_hold);
    }

    #[test]
    fn short_recovery_and_unrelated_unknown_source() {
        let settings = Settings {
            critical_recover: Duration::from_secs(5),
            ..enabled_settings()
        };
        let m = Monitor::new(settings, at(0));
        let bad = Sample {
            memory_free_ratio: Some(0.01),
            ..Sample::default()
        };
        let good = Sample {
            memory_free_ratio: Some(0.5),
            ..Sample::default()
        };
        m.feed_resources(&bad, SAMPLE_INTERVAL, at(0));
        assert!(m.feed_resources(&good, SAMPLE_INTERVAL, at(30)).hard_hold);
        assert!(!m.feed_resources(&good, SAMPLE_INTERVAL, at(60)).hard_hold);
    }

    #[test]
    fn missed_disk_sample_resets_hard_recovery() {
        let m = Monitor::new(enabled_settings(), at(0));
        let disk = |free: u64| Sample {
            disk_available_bytes: Some(free << 30),
            disk_total_bytes: Some(1_000_000_000_000),
            ..Sample::default()
        };
        m.feed_disk_at(&disk(10), Path::new("/a"), SAMPLE_INTERVAL, at(0));
        m.feed_disk_at(&disk(100), Path::new("/a"), SAMPLE_INTERVAL, at(30));
        assert!(
            m.feed_disk_at(&disk(100), Path::new("/a"), SAMPLE_INTERVAL, at(120))
                .hard_hold
        );
    }

    #[test]
    fn hard_sources_hold_until_their_own_continuous_recovery() {
        let cases = [
            (
                Sample {
                    macos: true,
                    kernel_memory_pressure: Some(KernelPressure::Critical),
                    ..Sample::default()
                },
                Sample {
                    macos: true,
                    kernel_memory_pressure: Some(KernelPressure::Normal),
                    ..Sample::default()
                },
            ),
            (
                Sample {
                    macos: true,
                    swap_bytes_per_sec: Some(200.0 * MIB),
                    ..Sample::default()
                },
                Sample {
                    macos: true,
                    swap_bytes_per_sec: Some(0.0),
                    ..Sample::default()
                },
            ),
            (
                Sample {
                    memory_free_ratio: Some(0.01),
                    ..Sample::default()
                },
                Sample {
                    memory_free_ratio: Some(0.5),
                    ..Sample::default()
                },
            ),
            (
                Sample {
                    low_memory: Some(true),
                    ..Sample::default()
                },
                Sample {
                    low_memory: Some(false),
                    ..Sample::default()
                },
            ),
            (
                Sample {
                    commit_ratio: Some(0.99),
                    ..Sample::default()
                },
                Sample {
                    commit_ratio: Some(0.5),
                    ..Sample::default()
                },
            ),
            (
                Sample {
                    thermal_critical: Some(true),
                    ..Sample::default()
                },
                Sample {
                    thermal_critical: Some(false),
                    ..Sample::default()
                },
            ),
        ];
        for (bad, good) in cases {
            let m = Monitor::new(enabled_settings(), at(0));
            let first = m.feed_resources(&bad, SAMPLE_INTERVAL, at(0));
            assert!(first.hard_hold);
            assert_eq!(first.level, Level::Critical);
            assert!(m.feed_resources(&good, SAMPLE_INTERVAL, at(30)).hard_hold);
            assert!(m.feed_resources(&good, SAMPLE_INTERVAL, at(60)).hard_hold);
            assert!(m.feed_resources(&good, SAMPLE_INTERVAL, at(90)).hard_hold);
            assert!(m.feed_resources(&good, SAMPLE_INTERVAL, at(119)).hard_hold);
            assert!(!m.feed_resources(&good, SAMPLE_INTERVAL, at(120)).hard_hold);
            assert_eq!(m.snapshot().level, Level::Ok);
        }
    }

    #[test]
    fn unknown_and_other_sources_cannot_clear_a_hold() {
        let m = Monitor::new(enabled_settings(), at(0));
        let bad = Sample {
            low_memory: Some(true),
            commit_ratio: Some(0.99),
            ..Sample::default()
        };
        assert!(m.feed_resources(&bad, SAMPLE_INTERVAL, at(0)).hard_hold);
        let one = Sample {
            low_memory: Some(false),
            ..Sample::default()
        };
        for t in (30..=180).step_by(30) {
            assert!(m.feed_resources(&one, SAMPLE_INTERVAL, at(t)).hard_hold);
        }
        let both = Sample {
            low_memory: Some(false),
            commit_ratio: Some(0.5),
            ..Sample::default()
        };
        m.feed_resources(&both, SAMPLE_INTERVAL, at(210));
        m.feed_resources(&Sample::default(), SAMPLE_INTERVAL, at(240));
        for t in [270, 300, 330] {
            assert!(m.feed_resources(&both, SAMPLE_INTERVAL, at(t)).hard_hold);
        }
        assert!(!m.feed_resources(&both, SAMPLE_INTERVAL, at(360)).hard_hold);
    }

    #[test]
    fn psi_disk_and_clock_gaps_preserve_independent_holds() {
        let m = Monitor::new(enabled_settings(), at(0));
        let bad = Sample {
            memory_psi: Some(Psi {
                full_avg10: 25.0,
                ..Psi::default()
            }),
            ..Sample::default()
        };
        let good = Sample {
            memory_psi: Some(Psi::default()),
            ..Sample::default()
        };
        let disk = |free: u64| Sample {
            disk_available_bytes: Some(free << 30),
            disk_total_bytes: Some(1_000_000_000_000),
            ..Sample::default()
        };
        assert!(m.feed_resources(&bad, SAMPLE_INTERVAL, at(0)).hard_hold);
        assert!(
            m.feed_disk_at(&disk(10), Path::new("/a"), SAMPLE_INTERVAL, at(0))
                .hard_hold
        );
        m.feed_disk_at(&disk(100), Path::new("/b"), SAMPLE_INTERVAL, at(30));
        m.feed_resources(&good, SAMPLE_INTERVAL, at(30));
        m.feed_resources(&good, SAMPLE_INTERVAL, at(60));
        m.feed_resources(&good, SAMPLE_INTERVAL, at(30)); // clock moved backwards
        m.feed_resources(&good, SAMPLE_INTERVAL, at(150)); // gap
        for t in [180, 210, 240] {
            m.feed_resources(&good, SAMPLE_INTERVAL, at(t));
        }
        assert!(m.snapshot().hard_hold); // disk A still held
        for t in [240, 270, 300] {
            assert!(
                m.feed_disk_at(&disk(100), Path::new("/a"), SAMPLE_INTERVAL, at(t))
                    .hard_hold
            );
        }
        assert!(
            !m.feed_disk_at(&disk(100), Path::new("/a"), SAMPLE_INTERVAL, at(330))
                .hard_hold
        );
    }

    #[test]
    fn load_is_soft_and_warning_requires_sustain() {
        let m = Monitor::new(enabled_settings(), at(0));
        let snap = m.feed_resources(&loaded(3.5), SAMPLE_INTERVAL, at(0));
        assert_eq!(snap.level, Level::Critical);
        assert!(!snap.hard_hold);
        let m = Monitor::new(enabled_settings(), at(0));
        for t in (0..180).step_by(30) {
            assert_eq!(
                m.feed_resources(&loaded(1.6), SAMPLE_INTERVAL, at(t)).level,
                Level::Ok
            );
        }
        assert_eq!(
            m.feed_resources(&loaded(1.6), SAMPLE_INTERVAL, at(180))
                .level,
            Level::Elevated
        );
    }

    fn at(secs: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000 + secs)
    }

    fn loaded(load: f64) -> Sample {
        Sample {
            load_per_core: Some(load),
            ..Sample::default()
        }
    }

    #[test]
    fn independent_feeds_preserve_state_and_do_not_recover_on_unknown_disk() {
        let m = Monitor::new(enabled_settings(), at(0));
        let disk = Sample {
            disk_available_bytes: Some(10 << 30),
            disk_total_bytes: Some(1_000_000_000_000),
            ..Sample::default()
        };
        for t in (0..=180).step_by(30) {
            m.feed_disk_at(&disk, Path::new("/a"), SAMPLE_INTERVAL, at(t));
            m.feed_resources(&loaded(3.5), SAMPLE_INTERVAL, at(t));
        }
        assert_eq!(m.snapshot().level, Level::Critical);
        for t in (210..=600).step_by(30) {
            m.feed_resources(&loaded(3.5), SAMPLE_INTERVAL, at(t));
            m.feed_disk_at(&Sample::default(), Path::new("/a"), SAMPLE_INTERVAL, at(t));
        }
        let snap = m.snapshot();
        assert_eq!(snap.disk_level, Level::Critical);
        assert_eq!(snap.disk_available_bytes, disk.disk_available_bytes);
        let snap = m.feed_disk_at(
            &Sample::default(),
            Path::new("/b"),
            SAMPLE_INTERVAL,
            at(630),
        );
        assert_eq!(snap.level, Level::Critical);
        // An unknown reading from another volume cannot erase A's held pressure.
        assert_eq!(snap.disk_level, Level::Critical);
        assert_eq!(snap.load_per_core, Some(3.5));
        assert_eq!(snap.disk_available_bytes, disk.disk_available_bytes);
    }

    #[test]
    fn resource_sampler_does_not_read_disk() {
        let sampler = SystemSampler::new(PathBuf::from("/missing/goat-volume"), None);
        let sample = sampler.sample_resources();
        assert_eq!(sample.disk_available_bytes, None);
        assert!(sample.memory_total_bytes.is_some());
        assert!(goat2_fleet::probe::read_disk(Path::new("/missing/goat-volume")).is_none());
    }

    #[test]
    fn independent_volumes_keep_holds_and_recover_only_on_own_readings() {
        let m = Monitor::new(enabled_settings(), at(0));
        let disk = |free: u64| Sample {
            disk_available_bytes: Some(free << 30),
            disk_total_bytes: Some(1_000_000_000_000),
            ..Sample::default()
        };
        for t in (0..=180).step_by(30) {
            m.feed_disk_at(&disk(10), Path::new("/a"), SAMPLE_INTERVAL, at(t));
            m.feed_disk_at(&disk(12), Path::new("/b"), SAMPLE_INTERVAL, at(t));
        }
        assert_eq!(m.snapshot().disk_level, Level::Critical);
        assert_eq!(m.snapshot().disk_available_bytes, Some(10 << 30));
        assert!(
            m.snapshot()
                .reasons
                .iter()
                .any(|r| r.message.contains("disk 10 GiB"))
        );
        for t in (210..=540).step_by(30) {
            m.feed_disk_at(&disk(100), Path::new("/b"), SAMPLE_INTERVAL, at(t));
        }
        let snap = m.feed_disk_at(
            &Sample::default(),
            Path::new("/b"),
            SAMPLE_INTERVAL,
            at(570),
        );
        assert_eq!(snap.disk_level, Level::Critical);
        assert_eq!(snap.disk_available_bytes, Some(10 << 30));
        assert!(!m.forget_disk_volume(Path::new("/a")));
        assert!(!m.forget_disk_volume(Path::new("/b")));
        m.feed_disk_at(&disk(100), Path::new("/b"), SAMPLE_INTERVAL, at(570));
        assert!(m.forget_disk_volume(Path::new("/b")));
        for t in (600..=900).step_by(30) {
            m.feed_disk_at(&disk(100), Path::new("/a"), SAMPLE_INTERVAL, at(t));
        }
        assert_eq!(m.snapshot().disk_level, Level::Ok);
    }

    #[test]
    fn disk_updates_do_not_keep_resource_evidence_fresh() {
        let m = Monitor::new(enabled_settings(), at(0));
        let disk = Sample {
            disk_available_bytes: Some(10 << 30),
            disk_total_bytes: Some(1_000_000_000_000),
            ..Sample::default()
        };
        m.feed_resources(&loaded(3.5), SAMPLE_INTERVAL, at(0));
        for t in (0..=180).step_by(30) {
            m.feed_disk_at(&disk, Path::new("/a"), SAMPLE_INTERVAL, at(t));
        }
        let snap = m.feed_resources(&loaded(3.5), SAMPLE_INTERVAL, at(180));
        assert_eq!(snap.disk_level, Level::Critical);
        assert_eq!(snap.load_per_core, Some(3.5));
        assert_eq!(m.inner.lock().unwrap().non_disk.level, Level::Critical);
    }

    #[test]
    fn disk_free_without_total_is_judged_by_absolute_thresholds() {
        for combined in [false, true] {
            let m = Monitor::new(enabled_settings(), at(0));
            let low = Sample {
                disk_available_bytes: Some(10 << 30),
                ..Sample::default()
            };
            for t in (0..=180).step_by(30) {
                if combined {
                    m.feed(&low, SAMPLE_INTERVAL, at(t));
                } else {
                    m.feed_disk_at(&low, Path::new("/a"), SAMPLE_INTERVAL, at(t));
                }
            }
            let snap = m.snapshot();
            assert_eq!(snap.disk_level, Level::Critical);
            assert_eq!(snap.disk_total_bytes, None);
            assert_eq!(snap.disk_available_bytes, low.disk_available_bytes);
        }
    }

    #[test]
    fn pending_stalls_use_settings_and_expire() {
        let settings = Settings {
            critical_event_loop_delay_ms: 8000,
            ..enabled_settings()
        };
        let monitor = Monitor::new(settings, at(0));
        monitor.feed(
            &Sample {
                event_loop_delay_ms: Some(3999),
                ..Sample::default()
            },
            SAMPLE_INTERVAL,
            at(0),
        );
        assert!(!monitor.has_pending_stalls(at(1)));
        monitor.feed(
            &Sample {
                event_loop_delay_ms: Some(4000),
                ..Sample::default()
            },
            SAMPLE_INTERVAL,
            at(2),
        );
        assert!(monitor.has_pending_stalls(at(601)));
        assert!(!monitor.has_pending_stalls(at(602)));
    }

    #[test]
    fn classify_uses_v1_thresholds_and_messages() {
        let s = enabled_settings();
        let (level, reasons) = classify(&loaded(3.2), &s, 1.0);
        assert_eq!(level, Level::Critical);
        assert_eq!(reasons[0].message, "load 3.2 per core (threshold 3)");
        assert_eq!(classify(&loaded(1.5), &s, 1.0).0, Level::Elevated);
        assert_eq!(classify(&loaded(1.4), &s, 1.0).0, Level::Ok);
        let mem = Sample {
            memory_free_ratio: Some(0.04),
            ..Sample::default()
        };
        let (level, reasons) = classify(&mem, &s, 1.0);
        assert_eq!(level, Level::Critical);
        assert_eq!(reasons[0].message, "memory 4% free (threshold 5%)");
        let cpu = Sample {
            cpu_utilization: Some(0.95),
            ..Sample::default()
        };
        assert_eq!(
            classify(&cpu, &s, 1.0).0,
            Level::Elevated,
            "CPU is never critical in v1"
        );
    }

    #[test]
    fn disk_floor_is_15_gib_on_a_large_volume_and_5_percent_on_a_small_one() {
        let s = enabled_settings();
        let tb = 1_000_000_000_000u64;
        let disk = |free_gib: f64, total: u64| Sample {
            disk_available_bytes: Some((free_gib * GIB) as u64),
            disk_total_bytes: Some(total),
            ..Sample::default()
        };
        let (level, reasons) = classify(&disk(14.0, tb), &s, 1.0);
        assert_eq!(level, Level::Critical);
        assert_eq!(
            reasons[0].message,
            "disk 14 GiB free (2%), under 15 GiB and 5%"
        );
        assert_eq!(classify(&disk(16.0, tb), &s, 1.0).0, Level::Elevated);
        assert_eq!(classify(&disk(60.0, tb), &s, 1.0).0, Level::Ok);
        // A 64 GiB volume: critical under 5% (3.2 GiB), elevated under 15% (9.6 GiB).
        let small = (64.0 * GIB) as u64;
        assert_eq!(classify(&disk(10.0, small), &s, 1.0).0, Level::Ok);
        assert_eq!(classify(&disk(9.0, small), &s, 1.0).0, Level::Elevated);
        assert_eq!(classify(&disk(3.0, small), &s, 1.0).0, Level::Critical);
    }

    #[test]
    fn a_level_rises_after_sustain_and_falls_after_recovery_with_hysteresis() {
        let s = enabled_settings();
        let mut st = State::new(at(0));
        st.step(&loaded(3.5), &s, at(0));
        assert_eq!(st.level, Level::Critical);
        st.step(&loaded(3.5), &s, at(179));
        assert_eq!(st.level, Level::Critical);
        st.step(&loaded(3.5), &s, at(180));
        assert_eq!(st.level, Level::Critical);
        assert_eq!(st.since, at(0));
        // 2.5 is under 3 but above 3 * 0.8: still inside the critical band, no recovery.
        st.step(&loaded(2.5), &s, at(200));
        st.step(&loaded(2.5), &s, at(600));
        assert_eq!(st.level, Level::Critical);
        // Clear of every loosened threshold for five minutes: back to ok.
        st.step(&loaded(0.5), &s, at(700));
        st.step(&loaded(0.5), &s, at(999));
        assert_eq!(st.level, Level::Critical);
        st.step(&loaded(0.5), &s, at(1000));
        assert_eq!(st.level, Level::Ok);
        assert!(st.reasons.is_empty());
    }

    #[test]
    fn critical_steps_down_to_elevated_while_readings_stay_in_the_elevated_band() {
        let s = enabled_settings();
        let mut st = State::new(at(0));
        st.step(&loaded(3.5), &s, at(0));
        st.step(&loaded(3.5), &s, at(180));
        assert_eq!(st.level, Level::Critical);
        st.step(&loaded(1.6), &s, at(200));
        st.step(&loaded(1.6), &s, at(500));
        assert_eq!(st.level, Level::Elevated);
    }

    #[test]
    fn repeated_stalls_raise_the_level_at_once_and_one_alone_does_not() {
        let s = enabled_settings();
        let stall = |ms| Sample {
            event_loop_delay_ms: Some(ms),
            ..Sample::default()
        };
        let mut st = State::new(at(0));
        st.step(&stall(6_000), &s, at(0));
        assert_eq!(st.level, Level::Ok);
        st.step(&stall(6_000), &s, at(30));
        assert_eq!(st.level, Level::Critical);
        assert_eq!(
            st.reasons[0].message,
            "GOAT server stalled 2 times over 5 s in 10 min (longest 6 s)"
        );
        let mut severe = State::new(at(0));
        severe.step(&stall(15_000), &s, at(0));
        assert_eq!(severe.level, Level::Critical);
    }

    #[test]
    fn the_monitor_combines_disk_and_other_signals_and_a_gap_restarts_evidence() {
        let m = Monitor::new(enabled_settings(), at(0));
        let low_disk = Sample {
            disk_available_bytes: Some((10.0 * GIB) as u64),
            disk_total_bytes: Some(1_000_000_000_000),
            ..Sample::default()
        };
        m.feed(&low_disk, SAMPLE_INTERVAL, at(0));
        // A gap never clears an active hard hold.
        m.feed(&low_disk, SAMPLE_INTERVAL, at(100));
        assert_eq!(
            m.feed(&low_disk, SAMPLE_INTERVAL, at(200)).level,
            Level::Critical
        );
        for t in (230..=380).step_by(30) {
            m.feed(&low_disk, SAMPLE_INTERVAL, at(t));
        }
        let snap = m.snapshot();
        assert_eq!(snap.level, Level::Critical);
        assert_eq!(snap.disk_level, Level::Critical);
        assert!(
            snap.busy_message()
                .starts_with("This Mac is busy: disk 10 GiB free"),
            "{}",
            snap.busy_message()
        );
    }

    #[test]
    fn a_backward_clock_jump_restarts_pressure_evidence() {
        let m = Monitor::new(enabled_settings(), at(1000));
        m.feed(&loaded(3.5), SAMPLE_INTERVAL, at(1000));
        m.feed(&loaded(3.5), SAMPLE_INTERVAL * 2, at(1150));
        m.feed(&loaded(3.5), SAMPLE_INTERVAL, at(1100));
        assert_eq!(
            m.feed(&loaded(3.5), SAMPLE_INTERVAL, at(1180)).level,
            Level::Critical
        );
    }

    #[test]
    fn a_sampling_gap_discards_stale_stall_evidence() {
        let m = Monitor::new(enabled_settings(), at(0));
        let stall = Sample {
            event_loop_delay_ms: Some(6_000),
            ..Sample::default()
        };
        m.feed(&stall, SAMPLE_INTERVAL, at(0));
        assert_eq!(m.feed(&stall, SAMPLE_INTERVAL, at(100)).level, Level::Ok);
    }

    #[test]
    fn cpu_utilization_takes_32_bit_wrapping_differences() {
        // Counters that did not move give no reading.
        assert_eq!(utilization((10, 100), (10, 100), false), None);
        assert_eq!(utilization((10, 100), (10, 100), true), None);
        // 30 idle of 120 ticks: 75% busy.
        assert_eq!(utilization((10, 100), (40, 220), false), Some(0.75));
        // macOS: idle and total both wrapped past 2^32 between the readings.
        let (idle0, total0) = (u64::from(u32::MAX - 9), u64::from(u32::MAX - 99));
        assert_eq!(utilization((idle0, total0), (20, 20), true), Some(0.75));
        // Without wrapping arithmetic the same readings are refused (counter reset).
        assert_eq!(utilization((idle0, total0), (20, 20), false), None);
        // Idle cannot outgrow the total.
        assert_eq!(utilization((0, 0), (50, 40), false), None);
    }

    #[test]
    fn the_system_sampler_reads_this_machine() {
        let dir = tempfile::tempdir().unwrap();
        let sampler = SystemSampler::new(dir.path().to_path_buf(), None);
        let sample = sampler.sample();
        if cfg!(any(target_os = "macos", target_os = "linux")) {
            assert!(sample.load_per_core.is_some());
            assert!(
                sample
                    .cpu_utilization
                    .is_some_and(|c| (0.0..=1.0).contains(&c))
            );
            assert!(
                sample
                    .memory_free_ratio
                    .is_some_and(|m| (0.0..=1.0).contains(&m))
            );
            assert!(sample.disk_available_bytes.is_some_and(|d| d > 0));
            assert!(sample.disk_total_bytes >= sample.disk_available_bytes);
        }
        if cfg!(target_os = "macos") {
            assert!(sample.kernel_memory_pressure.is_some());
            assert_eq!(sample.swap_bytes_per_sec, None, "no earlier reading yet");
            assert!(
                sampler
                    .sample()
                    .swap_bytes_per_sec
                    .is_some_and(|r| r >= 0.0)
            );
        } else {
            assert_eq!(sample.kernel_memory_pressure, None);
        }
    }

    // Recorded Macs: goat2-fleet's memory fixtures (a 32 GB Mac mini, 2026-12-05), each two
    // readings 30 s apart.
    const MAC_IDLE_BIG_CACHE: &str =
        include_str!("../../goat2-fleet/src/memory/fixtures/macos-idle-big-cache.txt");
    const MAC_ACTIVE_CACHE: &str =
        include_str!("../../goat2-fleet/src/memory/fixtures/macos-active-cache.txt");
    const MAC_WARN: &str = include_str!("../../goat2-fleet/src/memory/fixtures/macos-warn.txt");
    const MAC_HEAVY_SWAP: &str =
        include_str!("../../goat2-fleet/src/memory/fixtures/macos-heavy-swap.txt");

    /// The second of a recording's two readings as the Mac's sampler sees it, swap traffic taken
    /// from the first.
    fn mac_sample(recording: &str) -> Sample {
        let recs = goat2_fleet::memory::mac_recording(recording);
        let (a, b) = (&recs[0], &recs[1]);
        let available = b.vm.available_bytes(b.total_bytes);
        let reading = goat2_fleet::Reading {
            load_per_core: Some(0.2),
            memory_available_bytes: Some(available),
            memory_total_bytes: Some(b.total_bytes),
            kernel_memory_pressure: b.kernel,
            mac_vm: Some(b.vm),
            ..goat2_fleet::Reading::default()
        };
        let swap = goat2_fleet::memory::swap_rate(
            &a.vm,
            &b.vm,
            Duration::from_secs(b.at_secs - a.at_secs),
        );
        Sample::from_reading(&reading, swap)
    }

    /// The host's level once a reading has held for the sustain time (three minutes).
    fn held(sample: &Sample) -> Snapshot {
        let m = Monitor::new(enabled_settings(), at(0));
        for t in (0..=180).step_by(30) {
            m.feed(sample, SAMPLE_INTERVAL, at(t));
        }
        m.snapshot()
    }

    fn messages(snap: &Snapshot) -> Vec<&str> {
        snap.reasons.iter().map(|r| r.message.as_str()).collect()
    }

    #[test]
    fn a_mac_that_is_only_caching_stays_ok() {
        for recording in [MAC_IDLE_BIG_CACHE, MAC_ACTIVE_CACHE] {
            let snap = held(&mac_sample(recording));
            assert_eq!(snap.level, Level::Ok, "{:?}", messages(&snap));
        }
        // A Mac whose free + inactive pages are down to 3% while the kernel says normal (its
        // memory full of app memory and active file cache, nothing compressed yet): GOAT 1's
        // reading made this critical, and admission held new runs.
        let full_but_fine = Sample {
            memory_free_ratio: Some(0.03),
            kernel_memory_pressure: Some(KernelPressure::Normal),
            swap_bytes_per_sec: Some(0.0),
            ..Sample::default()
        };
        assert_eq!(held(&full_but_fine).level, Level::Ok);
    }

    #[test]
    fn the_kernel_warn_level_is_elevated() {
        let sample = mac_sample(MAC_WARN);
        // Activity Monitor would show 3.2 GB of 32 available; GOAT 1 read 20% free.
        assert_eq!(sample.memory_available_bytes, Some(3_441_655_808));
        let snap = held(&sample);
        assert_eq!(snap.level, Level::Elevated);
        assert_eq!(messages(&snap), ["macOS memory pressure warn"]);
    }

    #[test]
    fn heavy_swap_is_critical() {
        let snap = held(&mac_sample(MAC_HEAVY_SWAP));
        assert_eq!(snap.level, Level::Critical);
        assert_eq!(
            messages(&snap),
            [
                "macOS memory pressure critical; runs resume after triggering resources are observed healthy for 90 seconds",
                "swapping 223.6 MiB/s (threshold 128 MiB/s); runs resume after triggering resources are observed healthy for 90 seconds"
            ]
        );
        assert_eq!(
            snap.busy_message(),
            "This Mac is busy: macOS memory pressure critical; runs resume after triggering resources are observed healthy for 90 seconds; swapping 223.6 MiB/s (threshold 128 MiB/s); runs resume after triggering resources are observed healthy for 90 seconds"
        );
    }

    #[test]
    fn swap_traffic_raises_the_level_by_itself_and_zero_turns_it_off() {
        let s = enabled_settings();
        let swapping = |mib: f64| Sample {
            kernel_memory_pressure: Some(KernelPressure::Normal),
            swap_bytes_per_sec: Some(mib * MIB),
            ..Sample::default()
        };
        assert_eq!(classify(&swapping(15.0), &s, 1.0).0, Level::Ok);
        let (level, reasons) = classify(&swapping(16.0), &s, 1.0);
        assert_eq!(level, Level::Elevated);
        assert_eq!(reasons[0].message, "swapping 16 MiB/s (threshold 16 MiB/s)");
        assert_eq!(classify(&swapping(128.0), &s, 1.0).0, Level::Critical);
        let off = Settings {
            elevated_swap_mib_per_sec: 0.0,
            critical_swap_mib_per_sec: 0.0,
            ..enabled_settings()
        };
        assert_eq!(classify(&swapping(500.0), &off, 1.0).0, Level::Ok);
        assert_eq!(classify(&swapping(0.0), &off, 1.0).0, Level::Ok);
    }

    #[test]
    fn a_mac_whose_kernel_level_cannot_be_read_is_still_judged_by_swap_not_free_memory() {
        let s = enabled_settings();
        // The VM counters were read, the sysctl was not (review r1 P2).
        let mut reading = goat2_fleet::Reading {
            memory_available_bytes: Some(1 << 30),
            memory_total_bytes: Some(32 << 30),
            mac_vm: Some(goat2_fleet::memory::MacVm::default()),
            ..goat2_fleet::Reading::default()
        };
        let quiet = Sample::from_reading(&reading, Some(0.0));
        assert!(quiet.macos);
        assert_eq!(
            classify(&quiet, &s, 1.0).0,
            Level::Ok,
            "3% available is no signal on a Mac"
        );
        let thrashing = Sample::from_reading(&reading, Some(200.0 * MIB));
        assert_eq!(classify(&thrashing, &s, 1.0).0, Level::Critical);
        // Without the counters the reading is not known to be a Mac: v1's thresholds apply.
        reading.mac_vm = None;
        assert_eq!(
            classify(&Sample::from_reading(&reading, None), &s, 1.0).0,
            Level::Critical
        );
    }

    #[test]
    fn linux_keeps_mem_available_and_adds_psi() {
        let s = enabled_settings();
        let linux = |psi: Psi| Sample {
            memory_free_ratio: Some(0.4),
            memory_psi: Some(psi),
            ..Sample::default()
        };
        assert_eq!(classify(&linux(Psi::default()), &s, 1.0).0, Level::Ok);
        let (level, reasons) = classify(
            &linux(Psi {
                some_avg60: 12.0,
                ..Psi::default()
            }),
            &s,
            1.0,
        );
        assert_eq!(level, Level::Elevated);
        assert_eq!(
            reasons[0].message,
            "memory stalls work 12% of the last minute (threshold 10%)"
        );
        let (level, reasons) = classify(
            &linux(Psi {
                some_avg60: 40.0,
                full_avg10: 25.0,
                ..Psi::default()
            }),
            &s,
            1.0,
        );
        assert_eq!(level, Level::Critical);
        assert_eq!(
            reasons[0].message,
            "memory stalls all work 25% of the last 10 s (threshold 20%)"
        );
        // Without a kernel level, MemAvailable keeps v1's thresholds.
        let low = Sample {
            memory_free_ratio: Some(0.04),
            memory_psi: Some(Psi::default()),
            ..Sample::default()
        };
        assert_eq!(classify(&low, &s, 1.0).0, Level::Critical);
    }

    // Recorded Windows PC and Linux VM: goat2-fleet's memory fixtures.
    const WIN_IDLE: &str = include_str!("../../goat2-fleet/src/memory/fixtures/windows-idle.txt");
    const WIN_COMMIT: &str =
        include_str!("../../goat2-fleet/src/memory/fixtures/windows-commit.txt");
    const WIN_LOW_AVAILABLE: &str =
        include_str!("../../goat2-fleet/src/memory/fixtures/windows-low-available.txt");

    /// The first reading of a Windows recording as the host's sampler sees it.
    fn win_sample(recording: &str) -> Sample {
        let w = goat2_fleet::memory::win_recording(recording)[0].mem;
        Sample::from_reading(
            &goat2_fleet::Reading {
                memory_available_bytes: Some(w.available),
                memory_total_bytes: Some(w.total),
                low_memory: w.low_memory,
                commit_ratio: w.commit_ratio(),
                ..goat2_fleet::Reading::default()
            },
            None,
        )
    }

    #[test]
    fn windows_is_judged_by_available_memory_the_commit_charge_and_its_low_memory_event() {
        assert_eq!(held(&win_sample(WIN_IDLE)).level, Level::Ok);
        // 16 GiB committed but never touched: RAM is fine, the commit limit is not.
        let snap = held(&win_sample(WIN_COMMIT));
        assert_eq!(snap.level, Level::Elevated);
        assert_eq!(
            messages(&snap),
            ["memory commit 92% of its limit (threshold 90%)"]
        );
        // 16 GiB written: Task Manager's Available down to 8%.
        let snap = held(&win_sample(WIN_LOW_AVAILABLE));
        assert_eq!(snap.level, Level::Elevated);
        assert_eq!(messages(&snap), ["memory 8% free (threshold 10%)"]);
        // Windows' own low-memory event is critical by itself.
        let low = Sample {
            low_memory: Some(true),
            ..win_sample(WIN_IDLE)
        };
        let snap = held(&low);
        assert_eq!(snap.level, Level::Critical);
        assert_eq!(
            messages(&snap),
            [
                "Windows reports low memory; runs resume after triggering resources are observed healthy for 90 seconds"
            ]
        );
        let s = enabled_settings();
        let commit = |r: f64| Sample {
            commit_ratio: Some(r),
            ..Sample::default()
        };
        assert_eq!(classify(&commit(0.97), &s, 1.0).0, Level::Critical);
        let off = Settings {
            elevated_commit_percent: 0.0,
            critical_commit_percent: 0.0,
            ..enabled_settings()
        };
        assert_eq!(classify(&commit(0.99), &off, 1.0).0, Level::Ok);
    }

    #[test]
    fn inside_a_limited_cgroup_the_capped_memory_is_shown_and_the_machine_and_cgroup_psi_judge() {
        // pen-cc-03 (fixtures/linux-cgroup-limited.txt): the cgroup estimate leaves 4.7 GB of its
        // 15.7 GB limit (7.4 GB of active file cache counts as used), MemAvailable says 12.4 GB.
        let reading = goat2_fleet::Reading {
            memory_available_bytes: Some(4_680_470_528),
            memory_total_bytes: Some(15_706_882_048),
            machine_memory: Some((12_443_532 * 1024, 16_387_328 * 1024)),
            memory_psi: Some(Psi::default()),
            ..goat2_fleet::Reading::default()
        };
        let sample = Sample::from_reading(&reading, None);
        assert_eq!(sample.memory_available_bytes, Some(4_680_470_528));
        assert!((sample.memory_free_ratio.unwrap() - 0.7593).abs() < 0.0001);
        // A cache-full cgroup: the estimate would say 3% free; the machine and PSI say fine.
        let cache_full = Sample::from_reading(
            &goat2_fleet::Reading {
                memory_available_bytes: Some(500 << 20),
                ..reading.clone()
            },
            None,
        );
        assert_eq!(held(&cache_full).level, Level::Ok);
        // The cgroup stalling on its own limit is what raises the level.
        let stalled = Sample {
            memory_psi: Some(Psi {
                full_avg10: 30.0,
                ..Psi::default()
            }),
            ..cache_full
        };
        assert_eq!(held(&stalled).level, Level::Critical);
    }
}

#[cfg(test)]
#[path = "pressure_linux_tests.rs"]
mod pressure_linux_tests;
