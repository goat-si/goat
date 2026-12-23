//! The pressure monitor that samples this machine and holds both v1 pressure states (every signal but
//! the disk, and the disk alone), and the system sampler it reads.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use super::{
    GAP_FACTOR, Level, STALL_WINDOW, Sample, Settings, Snapshot, State, classify,
    disk_threshold_bytes, num,
};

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
    pub(super) inner: Mutex<MonitorState>,
}

#[derive(Debug)]
pub(super) struct MonitorState {
    pub(super) non_disk: State,
    legacy_disk: Option<DiskState>,
    disks: BTreeMap<PathBuf, DiskState>,
    last_resources: Option<SystemTime>,
    created: SystemTime,
    watchdog: WatchdogState,
    watchdog_hook: Option<WatchdogHook>,
}

#[derive(Debug)]
pub(super) struct DiskState {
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

pub(super) fn stale(last: Option<SystemTime>, interval: Duration, now: SystemTime) -> bool {
    last.is_some_and(|last| {
        now.duration_since(last)
            .map_or(true, |elapsed| elapsed > interval * GAP_FACTOR)
    })
}

// A missing expected check breaks continuous hard recovery. An injected recovery shorter than
// the sampling interval intentionally needs only the next reading, so it retains legacy gap rules.
pub(super) fn missed_hard_sample(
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
