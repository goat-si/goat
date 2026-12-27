//! H-23 low-memory watchdog for the GOAT 2 host (`goat2-host-kit`).
//!
//! Evaluates each resource [`Sample`] on OS-accurate signals:
//! - macOS (`sample.macos == true`): kernel memory pressure (`Warn`/`Critical`) and swap traffic only;
//!   never judges raw `memory_free_ratio` because healthy macOS fills RAM with purgeable file cache.
//! - Linux: machine `MemAvailable` (`sample.memory_free_ratio`, already machine-wide inside cgroups)
//!   and Linux memory PSI (`some_avg10`+`some_avg60` / `full_avg10`+`full_avg60`), gated on
//!   effective free-memory scarcity (`min(machine, cgroup)`) with a sustained extreme-PSI bypass.
//! - Windows: `LowMemoryResourceNotification` (`sample.low_memory`), `commit_ratio`, and available ratio.
//!
//! Designed to be evaluated purely under [`crate::pressure::Monitor`]'s mutex and executed
//! (`heap::release_free_heap`, `tracing::warn!`, optional hook) strictly *after* dropping the lock,
//! without mutating `pressure::Monitor`'s sustain state machine.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use crate::pressure::{KernelPressure, Sample};

const MIB: f64 = 1024.0 * 1024.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum WatchdogSeverity {
    Normal,
    Warning,
    Critical,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WatchdogConfig {
    pub enabled: bool,
    /// Non-macOS available-memory ratio warning threshold (e.g. 0.10 = 10% remaining).
    pub warning_free_ratio: f64,
    /// Non-macOS available-memory ratio critical threshold (e.g. 0.05 = 5% remaining).
    pub critical_free_ratio: f64,
    /// Linux memory PSI `some` avg10 warning threshold (%).
    pub warning_psi_some_avg10: f64,
    /// Linux memory PSI `some` avg60 sustained warning threshold (%).
    pub warning_psi_some_avg60: f64,
    /// Linux memory PSI `full` avg10 critical threshold (%).
    pub critical_psi_full_avg10: f64,
    /// Linux memory PSI `full` avg60 sustained critical threshold (%).
    pub critical_psi_full_avg60: f64,
    /// Maximum effective free-memory ratio under which Linux PSI `some` may trigger Warning.
    pub warning_psi_max_free_ratio: f64,
    /// Maximum effective free-memory ratio under which Linux PSI `full` may trigger Critical.
    pub critical_psi_max_free_ratio: f64,
    /// High-water Linux PSI `full` avg10 bypass for sustained extreme thrashing (e.g. MemoryHigh-only cgroups).
    pub extreme_psi_full_avg10: f64,
    /// High-water Linux PSI `full` avg60 bypass paired with `extreme_psi_full_avg10`.
    pub extreme_psi_full_avg60: f64,
    /// macOS swap traffic warning threshold (bytes/sec).
    pub warning_swap_bytes_per_sec: f64,
    /// macOS swap traffic critical threshold (bytes/sec).
    pub critical_swap_bytes_per_sec: f64,
    /// Windows commit charge ratio warning threshold (0..1).
    pub warning_commit_ratio: f64,
    /// Windows commit charge ratio critical threshold (0..1).
    pub critical_commit_ratio: f64,
    pub warning_cooldown: Duration,
    pub critical_cooldown: Duration,
}

impl Default for WatchdogConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            warning_free_ratio: 0.10,
            critical_free_ratio: 0.05,
            warning_psi_some_avg10: 25.0,
            warning_psi_some_avg60: 10.0,
            critical_psi_full_avg10: 10.0,
            critical_psi_full_avg60: 5.0,
            warning_psi_max_free_ratio: 0.30,
            critical_psi_max_free_ratio: 0.20,
            extreme_psi_full_avg10: 50.0,
            extreme_psi_full_avg60: 30.0,
            warning_swap_bytes_per_sec: 16.0 * MIB,
            critical_swap_bytes_per_sec: 64.0 * MIB,
            warning_commit_ratio: 0.90,
            critical_commit_ratio: 0.95,
            warning_cooldown: Duration::from_secs(30),
            critical_cooldown: Duration::from_secs(15),
        }
    }
}

impl WatchdogConfig {
    /// Parses `GOAT2_LOW_MEMORY_WATCHDOG` (`0`, `false`, `off` disable the watchdog; default enabled).
    pub fn enabled_from_str(value: Option<&str>) -> bool {
        !matches!(
            value.map(|s| s.trim().to_ascii_lowercase()).as_deref(),
            Some("0" | "false" | "off")
        )
    }

    pub fn from_env() -> Self {
        let enabled =
            Self::enabled_from_str(std::env::var("GOAT2_LOW_MEMORY_WATCHDOG").ok().as_deref());
        Self {
            enabled,
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct WatchdogTrigger {
    pub severity: WatchdogSeverity,
    pub reason: &'static str,
    pub trigger_count: u64,
    pub memory_free_ratio: Option<f64>,
    pub memory_available_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchdogStatus {
    pub enabled: bool,
    pub severity: WatchdogSeverity,
    pub trigger_count: u64,
    pub samples_evaluated: u64,
    pub last_reason: Option<&'static str>,
    pub last_trigger_at: Option<SystemTime>,
}

/// Optional callback invoked strictly *after* [`crate::pressure::Monitor`] drops its internal lock.
#[derive(Clone)]
pub struct WatchdogHook(Arc<dyn Fn(&WatchdogTrigger) + Send + Sync>);

impl WatchdogHook {
    pub fn new(callback: impl Fn(&WatchdogTrigger) + Send + Sync + 'static) -> Self {
        Self(Arc::new(callback))
    }

    pub fn invoke(&self, trigger: &WatchdogTrigger) {
        (self.0)(trigger);
    }
}

impl std::fmt::Debug for WatchdogHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WatchdogHook(..)")
    }
}

/// Effective free-memory ratio for Linux PSI gating: takes the minimum of the machine-wide
/// `memory_free_ratio` and the cgroup-capped `memory_available_bytes / memory_total_bytes` so
/// limited containers still trigger when their cgroup is tight while bare-metal hosts use
/// `MemAvailable`. Ignores non-finite ratios and zero totals.
fn effective_free_ratio(sample: &Sample) -> Option<f64> {
    let machine = sample.memory_free_ratio.filter(|r| r.is_finite());
    let cgroup = match (sample.memory_available_bytes, sample.memory_total_bytes) {
        (Some(avail), Some(total)) if total > 0 => Some((avail.min(total) as f64) / (total as f64)),
        _ => None,
    };
    match (machine, cgroup) {
        (Some(m), Some(c)) => Some(m.min(c)),
        (Some(r), None) | (None, Some(r)) => Some(r),
        (None, None) => None,
    }
}

/// Classify a resource sample on OS-accurate low-memory signals.
pub fn classify_memory(sample: &Sample, cfg: &WatchdogConfig) -> (WatchdogSeverity, &'static str) {
    if sample.macos || sample.kernel_memory_pressure.is_some() {
        // macOS: healthy Macs keep RAM full with purgeable file cache; never judge memory_free_ratio.
        if matches!(
            sample.kernel_memory_pressure,
            Some(KernelPressure::Critical)
        ) {
            return (WatchdogSeverity::Critical, "macos_kernel_pressure_critical");
        }
        if sample
            .swap_bytes_per_sec
            .is_some_and(|rate| rate.is_finite() && rate >= cfg.critical_swap_bytes_per_sec)
        {
            return (WatchdogSeverity::Critical, "macos_swap_critical");
        }
        if matches!(sample.kernel_memory_pressure, Some(KernelPressure::Warn)) {
            return (WatchdogSeverity::Warning, "macos_kernel_pressure_warn");
        }
        if sample
            .swap_bytes_per_sec
            .is_some_and(|rate| rate.is_finite() && rate >= cfg.warning_swap_bytes_per_sec)
        {
            return (WatchdogSeverity::Warning, "macos_swap_warning");
        }
        return (WatchdogSeverity::Normal, "ok");
    }

    let eff_free = effective_free_ratio(sample);

    // Critical checks first (Linux & Windows).
    if sample.low_memory == Some(true) {
        return (WatchdogSeverity::Critical, "os_low_memory");
    }
    if sample.memory_psi.is_some_and(|psi| {
        if !psi.full_avg10.is_finite() || !psi.full_avg60.is_finite() {
            return false;
        }
        let sustained_scarce = psi.full_avg10 >= cfg.critical_psi_full_avg10
            && psi.full_avg60 >= cfg.critical_psi_full_avg60
            && eff_free.is_none_or(|ratio| ratio <= cfg.critical_psi_max_free_ratio);
        let sustained_extreme = psi.full_avg10 >= cfg.extreme_psi_full_avg10
            && psi.full_avg60 >= cfg.extreme_psi_full_avg60;
        sustained_scarce || sustained_extreme
    }) {
        return (WatchdogSeverity::Critical, "linux_memory_psi_full");
    }
    if sample
        .commit_ratio
        .is_some_and(|ratio| ratio.is_finite() && ratio >= cfg.critical_commit_ratio)
    {
        return (WatchdogSeverity::Critical, "windows_commit_critical");
    }
    if sample
        .memory_free_ratio
        .is_some_and(|ratio| ratio.is_finite() && ratio <= cfg.critical_free_ratio)
    {
        return (WatchdogSeverity::Critical, "memory_available_critical");
    }

    // Warning checks (Linux & Windows).
    if sample.memory_psi.is_some_and(|psi| {
        psi.some_avg10.is_finite()
            && psi.some_avg60.is_finite()
            && psi.some_avg10 >= cfg.warning_psi_some_avg10
            && psi.some_avg60 >= cfg.warning_psi_some_avg60
            && eff_free.is_none_or(|ratio| ratio <= cfg.warning_psi_max_free_ratio)
    }) {
        return (WatchdogSeverity::Warning, "linux_memory_psi_some");
    }
    if sample
        .commit_ratio
        .is_some_and(|ratio| ratio.is_finite() && ratio >= cfg.warning_commit_ratio)
    {
        return (WatchdogSeverity::Warning, "windows_commit_warning");
    }
    if sample
        .memory_free_ratio
        .is_some_and(|ratio| ratio.is_finite() && ratio <= cfg.warning_free_ratio)
    {
        return (WatchdogSeverity::Warning, "memory_available_warning");
    }

    (WatchdogSeverity::Normal, "ok")
}

/// Pure low-memory watchdog state machine held inside [`crate::pressure::Monitor`].
#[derive(Debug)]
pub struct WatchdogState {
    config: WatchdogConfig,
    severity: WatchdogSeverity,
    trigger_count: u64,
    samples_evaluated: u64,
    last_reason: Option<&'static str>,
    last_trigger_at: Option<SystemTime>,
    last_trigger_severity: Option<WatchdogSeverity>,
}

impl WatchdogState {
    pub fn new(config: WatchdogConfig) -> Self {
        Self {
            config,
            severity: WatchdogSeverity::Normal,
            trigger_count: 0,
            samples_evaluated: 0,
            last_reason: None,
            last_trigger_at: None,
            last_trigger_severity: None,
        }
    }

    pub fn evaluate(&mut self, sample: &Sample, now: SystemTime) -> Option<WatchdogTrigger> {
        self.samples_evaluated = self.samples_evaluated.saturating_add(1);
        let (severity, reason) = classify_memory(sample, &self.config);
        self.severity = severity;
        if !self.config.enabled || severity == WatchdogSeverity::Normal {
            return None;
        }
        if !self.cooldown_elapsed(severity, now) {
            return None;
        }
        self.trigger_count = self.trigger_count.saturating_add(1);
        self.last_reason = Some(reason);
        self.last_trigger_at = Some(now);
        self.last_trigger_severity = Some(severity);
        Some(WatchdogTrigger {
            severity,
            reason,
            trigger_count: self.trigger_count,
            memory_free_ratio: sample.memory_free_ratio,
            memory_available_bytes: sample.memory_available_bytes,
        })
    }

    pub fn status(&self) -> WatchdogStatus {
        WatchdogStatus {
            enabled: self.config.enabled,
            severity: self.severity,
            trigger_count: self.trigger_count,
            samples_evaluated: self.samples_evaluated,
            last_reason: self.last_reason,
            last_trigger_at: self.last_trigger_at,
        }
    }

    fn cooldown_elapsed(&self, severity: WatchdogSeverity, now: SystemTime) -> bool {
        let (Some(last_at), Some(last_sev)) = (self.last_trigger_at, self.last_trigger_severity)
        else {
            return true;
        };
        // Escalation Warning -> Critical bypasses warning cooldown immediately.
        if severity == WatchdogSeverity::Critical && last_sev == WatchdogSeverity::Warning {
            return true;
        }
        let cooldown = match severity {
            WatchdogSeverity::Critical => self.config.critical_cooldown,
            WatchdogSeverity::Warning | WatchdogSeverity::Normal => self.config.warning_cooldown,
        };
        // Backward clock jump (Err) is treated as elapsed so the watchdog never wedges.
        match now.duration_since(last_at) {
            Ok(elapsed) => elapsed >= cooldown,
            Err(_) => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use super::*;
    use crate::pressure::{Level, Monitor, Psi, Settings};

    #[test]
    fn kill_switch_parser_defaults_on_and_disables_explicitly() {
        assert!(WatchdogConfig::enabled_from_str(None));
        assert!(WatchdogConfig::enabled_from_str(Some("1")));
        assert!(WatchdogConfig::enabled_from_str(Some("true")));
        assert!(!WatchdogConfig::enabled_from_str(Some("0")));
        assert!(!WatchdogConfig::enabled_from_str(Some("false")));
        assert!(!WatchdogConfig::enabled_from_str(Some("OFF")));
    }

    #[test]
    fn macos_never_false_triggers_on_low_free_ratio_from_file_cache() {
        let cfg = WatchdogConfig::default();
        let healthy_mac = Sample {
            macos: true,
            memory_free_ratio: Some(0.01), // File cache filled RAM; kernel says Normal.
            kernel_memory_pressure: Some(KernelPressure::Normal),
            swap_bytes_per_sec: Some(0.0),
            ..Sample::default()
        };
        assert_eq!(
            classify_memory(&healthy_mac, &cfg),
            (WatchdogSeverity::Normal, "ok")
        );

        let warn_mac = Sample {
            macos: true,
            kernel_memory_pressure: Some(KernelPressure::Warn),
            ..Sample::default()
        };
        assert_eq!(
            classify_memory(&warn_mac, &cfg),
            (WatchdogSeverity::Warning, "macos_kernel_pressure_warn")
        );

        let crit_mac = Sample {
            macos: true,
            kernel_memory_pressure: Some(KernelPressure::Critical),
            ..Sample::default()
        };
        assert_eq!(
            classify_memory(&crit_mac, &cfg),
            (WatchdogSeverity::Critical, "macos_kernel_pressure_critical")
        );

        // Matches pressure.rs:2081 — kernel_memory_pressure present with macos: false must still
        // take the macOS path (e.g. host_statistics64 unavailable or Sample::reading() round-trip).
        let kernel_only_normal = Sample {
            macos: false,
            memory_free_ratio: Some(0.03),
            kernel_memory_pressure: Some(KernelPressure::Normal),
            ..Sample::default()
        };
        assert_eq!(
            classify_memory(&kernel_only_normal, &cfg),
            (WatchdogSeverity::Normal, "ok")
        );
        let kernel_only_warn = Sample {
            macos: false,
            kernel_memory_pressure: Some(KernelPressure::Warn),
            ..Sample::default()
        };
        assert_eq!(
            classify_memory(&kernel_only_warn, &cfg),
            (WatchdogSeverity::Warning, "macos_kernel_pressure_warn")
        );
    }

    #[test]
    fn linux_and_windows_signals_classify_warning_and_critical_accurately() {
        let cfg = WatchdogConfig::default();

        let linux_warn = Sample {
            memory_free_ratio: Some(0.08),
            ..Sample::default()
        };
        assert_eq!(
            classify_memory(&linux_warn, &cfg),
            (WatchdogSeverity::Warning, "memory_available_warning")
        );

        let linux_psi_crit = Sample {
            memory_free_ratio: Some(0.18),
            memory_psi: Some(Psi {
                some_avg10: 30.0,
                some_avg60: 15.0,
                full_avg10: 12.0,
                full_avg60: 6.0,
            }),
            ..Sample::default()
        };
        assert_eq!(
            classify_memory(&linux_psi_crit, &cfg),
            (WatchdogSeverity::Critical, "linux_memory_psi_full")
        );

        let win_low = Sample {
            low_memory: Some(true),
            ..Sample::default()
        };
        assert_eq!(
            classify_memory(&win_low, &cfg),
            (WatchdogSeverity::Critical, "os_low_memory")
        );

        let win_commit = Sample {
            commit_ratio: Some(0.92),
            ..Sample::default()
        };
        assert_eq!(
            classify_memory(&win_commit, &cfg),
            (WatchdogSeverity::Warning, "windows_commit_warning")
        );
    }

    #[test]
    fn linux_psi_spike_with_ample_free_ram_does_not_trigger_critical() {
        let cfg = WatchdogConfig::default();
        // 60% free RAM with brief or moderate PSI spike must NOT trigger Critical or Warning.
        let ample_ram_spike = Sample {
            memory_free_ratio: Some(0.60),
            memory_psi: Some(Psi {
                some_avg10: 40.0,
                some_avg60: 15.0,
                full_avg10: 15.0,
                full_avg60: 8.0,
            }),
            ..Sample::default()
        };
        assert_eq!(
            classify_memory(&ample_ram_spike, &cfg),
            (WatchdogSeverity::Normal, "ok")
        );

        // Brief 10s spike (full_avg60 == 0.0) even at 18% free RAM must NOT trigger Critical.
        let transient_spike = Sample {
            memory_free_ratio: Some(0.18),
            memory_psi: Some(Psi {
                some_avg10: 30.0,
                some_avg60: 2.0,
                full_avg10: 15.0,
                full_avg60: 0.0,
            }),
            ..Sample::default()
        };
        assert_ne!(
            classify_memory(&transient_spike, &cfg).0,
            WatchdogSeverity::Critical
        );

        // Sustained PSI with <=20% free RAM MUST trigger Critical.
        let scarce_sustained = Sample {
            memory_free_ratio: Some(0.20),
            memory_psi: Some(Psi {
                some_avg10: 35.0,
                some_avg60: 18.0,
                full_avg10: 12.0,
                full_avg60: 6.0,
            }),
            ..Sample::default()
        };
        assert_eq!(
            classify_memory(&scarce_sustained, &cfg),
            (WatchdogSeverity::Critical, "linux_memory_psi_full")
        );

        // Sustained `some` PSI with 25% free RAM triggers Warning (not Critical).
        let scarce_some_warn = Sample {
            memory_free_ratio: Some(0.25),
            memory_psi: Some(Psi {
                some_avg10: 30.0,
                some_avg60: 12.0,
                full_avg10: 2.0,
                full_avg60: 1.0,
            }),
            ..Sample::default()
        };
        assert_eq!(
            classify_memory(&scarce_some_warn, &cfg),
            (WatchdogSeverity::Warning, "linux_memory_psi_some")
        );

        // Tight cgroup (10% free of 4 GiB limit) on a 60% free host MUST still trigger Critical.
        let tight_cgroup = Sample {
            memory_free_ratio: Some(0.60),
            memory_available_bytes: Some(400 * 1024 * 1024),
            memory_total_bytes: Some(4 * 1024 * 1024 * 1024),
            memory_psi: Some(Psi {
                some_avg10: 40.0,
                some_avg60: 20.0,
                full_avg10: 15.0,
                full_avg60: 8.0,
            }),
            ..Sample::default()
        };
        assert_eq!(
            classify_memory(&tight_cgroup, &cfg),
            (WatchdogSeverity::Critical, "linux_memory_psi_full")
        );

        // MemoryHigh-only cgroup (host 60% free, no memory.max) with sustained extreme PSI bypasses ratio gate.
        let memory_high_extreme = Sample {
            memory_free_ratio: Some(0.60),
            memory_psi: Some(Psi {
                some_avg10: 75.0,
                some_avg60: 55.0,
                full_avg10: 55.0,
                full_avg60: 35.0,
            }),
            ..Sample::default()
        };
        assert_eq!(
            classify_memory(&memory_high_extreme, &cfg),
            (WatchdogSeverity::Critical, "linux_memory_psi_full")
        );

        // Missing or NaN free ratio + zero total must not silently disable sustained PSI Critical.
        let nan_ratio = Sample {
            memory_free_ratio: Some(f64::NAN),
            memory_available_bytes: Some(100),
            memory_total_bytes: Some(0),
            memory_psi: Some(Psi {
                some_avg10: 35.0,
                some_avg60: 18.0,
                full_avg10: 12.0,
                full_avg60: 6.0,
            }),
            ..Sample::default()
        };
        assert_eq!(
            classify_memory(&nan_ratio, &cfg),
            (WatchdogSeverity::Critical, "linux_memory_psi_full")
        );

        // Non-finite avg60 is safely ignored.
        let nan_psi = Sample {
            memory_free_ratio: Some(0.15),
            memory_psi: Some(Psi {
                some_avg10: 35.0,
                some_avg60: f64::NAN,
                full_avg10: 15.0,
                full_avg60: f64::NAN,
            }),
            ..Sample::default()
        };
        assert_eq!(
            classify_memory(&nan_psi, &cfg),
            (WatchdogSeverity::Normal, "ok")
        );
    }

    #[test]
    fn cooldown_escalation_and_backward_clock_jumps_behave_deterministically() {
        let mut wd = WatchdogState::new(WatchdogConfig::default());
        let t0 = UNIX_EPOCH + Duration::from_secs(1_000);
        let warn_sample = Sample {
            memory_free_ratio: Some(0.08),
            ..Sample::default()
        };
        let crit_sample = Sample {
            memory_free_ratio: Some(0.03),
            ..Sample::default()
        };

        // First warning triggers immediately.
        let first = wd.evaluate(&warn_sample, t0).expect("first warning");
        assert_eq!(first.severity, WatchdogSeverity::Warning);
        assert_eq!(first.trigger_count, 1);

        // Within 30s warning cooldown: suppressed.
        assert!(
            wd.evaluate(&warn_sample, t0 + Duration::from_secs(10))
                .is_none()
        );

        // Escalation Warning -> Critical bypasses warning cooldown immediately.
        let escalated = wd
            .evaluate(&crit_sample, t0 + Duration::from_secs(11))
            .expect("critical escalation");
        assert_eq!(escalated.severity, WatchdogSeverity::Critical);
        assert_eq!(escalated.trigger_count, 2);

        // Backward clock jump does not wedge the watchdog.
        let jumped = wd
            .evaluate(&crit_sample, UNIX_EPOCH + Duration::from_secs(500))
            .expect("backward clock jump");
        assert_eq!(jumped.trigger_count, 3);
    }

    #[test]
    fn monitor_invokes_watchdog_outside_mutex_without_mutating_sustain_level() {
        let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(2_000);
        let hook_calls = Arc::new(AtomicUsize::new(0));
        let monitor = Arc::new(Monitor::new_with_watchdog(
            Settings::default(),
            t0,
            WatchdogConfig::default(),
        ));

        // Register a hook that re-enters monitor.snapshot() and monitor.watchdog_status().
        // If Monitor held its mutex during watchdog reclaim, this test would deadlock!
        let monitor_for_hook = Arc::clone(&monitor);
        let hook_calls_clone = Arc::clone(&hook_calls);
        monitor.set_watchdog_hook(WatchdogHook::new(move |trigger| {
            let _snap = monitor_for_hook.snapshot();
            let status = monitor_for_hook.watchdog_status();
            assert_eq!(status.trigger_count, trigger.trigger_count);
            hook_calls_clone.fetch_add(1, Ordering::SeqCst);
        }));

        // Single brief low-memory sample triggers immediate watchdog reclaim while pressure sustain stays Ok.
        let low = Sample {
            memory_free_ratio: Some(0.08),
            memory_available_bytes: Some(256 * 1024 * 1024),
            ..Sample::default()
        };
        let snap =
            monitor.feed_resources(&low, Duration::from_secs(5), t0 + Duration::from_secs(5));
        assert_eq!(snap.level, Level::Ok);
        assert_eq!(hook_calls.load(Ordering::SeqCst), 1);
        assert_eq!(monitor.watchdog_status().trigger_count, 1);
    }
}
