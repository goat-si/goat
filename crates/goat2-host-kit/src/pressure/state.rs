//! v1 PressureState and the snapshot it reports: the held level, sustain and recovery timers, and the
//! per-signal readings.

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use super::{
    EXIT_RATIO, HardEvidence, HardSource, Level, Reason, STALL_WINDOW, Sample, Settings, Signal,
    Stall, classify, hard_readings, hard_reason, stall_pressure,
};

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
    pub(super) stalls: Vec<Stall>,
    pub(super) hard: BTreeMap<HardSource, HardEvidence>,
    pub(super) hard_since: Option<SystemTime>,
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
    pub(super) fn restart_evidence(&mut self) {
        self.at_least_elevated = None;
        self.at_least_critical = None;
        self.at_most_ok = None;
        self.at_most_elevated = None;
        self.stalls.clear();
        self.restart_hard_recovery();
    }

    pub(super) fn restart_hard_recovery(&mut self) {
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

    /// OS-appropriate pressure subject label for a given `std::env::consts::OS` value.
    pub fn busy_label_for_os(os: &str) -> &'static str {
        if os == "macos" {
            "This Mac is busy"
        } else {
            "This machine is busy"
        }
    }

    /// OS-appropriate pressure subject label for this host platform.
    pub fn host_busy_label() -> &'static str {
        Self::busy_label_for_os(std::env::consts::OS)
    }

    /// One line for logs and the queued-run reason, OS-aware
    /// ("This Mac is busy: <reasons>" on macOS, "This machine is busy: <reasons>" on Linux/Windows).
    pub fn busy_message(&self) -> String {
        self.busy_message_for_os(std::env::consts::OS)
    }

    /// Format the busy message for an explicit `std::env::consts::OS` value.
    pub fn busy_message_for_os(&self, os: &str) -> String {
        let prefix = Self::busy_label_for_os(os);
        let reasons: Vec<&str> = self.reasons.iter().map(|r| r.message.as_str()).collect();
        if reasons.is_empty() {
            prefix.to_owned()
        } else {
            format!("{prefix}: {}", reasons.join("; "))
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
