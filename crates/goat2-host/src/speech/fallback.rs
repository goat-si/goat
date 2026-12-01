//! GPU-to-CPU crash fallback state machine for local speech transcription.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// User or host preference for speech inference acceleration.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum AccelerationPreference {
    /// Prefer GPU when available, falling back to CPU on crashes.
    #[default]
    Auto,
    /// Explicitly request a specific GPU device, still falling back to CPU on crashes.
    Gpu { device: String },
    /// Always run on CPU.
    Cpu,
}

/// Active runtime compute backend for speech inference.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ActiveAccelerator {
    Gpu { device: String },
    Cpu,
}

impl ActiveAccelerator {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Gpu { .. } => "gpu",
            Self::Cpu => "cpu",
        }
    }

    pub fn is_gpu(&self) -> bool {
        matches!(self, Self::Gpu { .. })
    }

    pub fn is_cpu(&self) -> bool {
        matches!(self, Self::Cpu)
    }
}

/// Classification of a speech inference crash event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CrashKind {
    ProcessCrash { exit_code: Option<i32> },
    GpuInitFailed { detail: String },
    DeviceLost { detail: String },
    Oom { detail: String },
    Timeout { detail: String },
}

impl CrashKind {
    /// Fatal GPU errors trigger immediate demotion to CPU.
    pub fn is_fatal_gpu_error(&self) -> bool {
        matches!(
            self,
            Self::GpuInitFailed { .. } | Self::DeviceLost { .. } | Self::Oom { .. }
        )
    }

    pub fn reason_label(&self) -> String {
        match self {
            Self::ProcessCrash {
                exit_code: Some(code),
            } => format!("worker process crashed (exit code {code})"),
            Self::ProcessCrash { exit_code: None } => "worker process crashed".to_owned(),
            Self::GpuInitFailed { detail } => format!("GPU initialization failed: {detail}"),
            Self::DeviceLost { detail } => format!("GPU device lost: {detail}"),
            Self::Oom { detail } => format!("GPU out of memory: {detail}"),
            Self::Timeout { detail } => format!("worker timed out: {detail}"),
        }
    }
}

/// Threshold configuration for GPU-to-CPU crash fallback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FallbackConfig {
    /// Number of fatal GPU crashes (init failure, device lost, OOM) in `window` before demoting.
    pub fatal_gpu_threshold: u32,
    /// Number of generic worker crashes or timeouts in `window` before demoting.
    pub worker_crash_threshold: u32,
    /// Sliding time window over which crashes are counted.
    pub window: Duration,
}

impl Default for FallbackConfig {
    fn default() -> Self {
        Self {
            fatal_gpu_threshold: 1,
            worker_crash_threshold: 2,
            window: Duration::from_secs(300),
        }
    }
}

/// Outcome of recording a crash in [AccelerationStateMachine].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FallbackDecision {
    pub previous_backend: ActiveAccelerator,
    pub active_backend: ActiveAccelerator,
    pub fallback_triggered: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub crash_count: u32,
}

/// Point-in-time snapshot of the acceleration fallback state machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccelerationSnapshot {
    pub preference: AccelerationPreference,
    pub gpu_available: bool,
    pub active_backend: ActiveAccelerator,
    pub fallback_active: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_reason: Option<String>,
    pub recent_crash_count: u32,
}

struct InnerState {
    preference: AccelerationPreference,
    gpu_available: bool,
    default_gpu_device: String,
    active_backend: ActiveAccelerator,
    fallback_active: bool,
    fallback_reason: Option<String>,
    crashes: VecDeque<(Instant, CrashKind)>,
}

impl InnerState {
    fn preferred_backend(&self) -> ActiveAccelerator {
        match &self.preference {
            AccelerationPreference::Cpu => ActiveAccelerator::Cpu,
            AccelerationPreference::Auto => {
                if self.gpu_available {
                    ActiveAccelerator::Gpu {
                        device: self.default_gpu_device.clone(),
                    }
                } else {
                    ActiveAccelerator::Cpu
                }
            }
            AccelerationPreference::Gpu { device } => {
                if self.gpu_available {
                    let chosen = if device.trim().is_empty() {
                        self.default_gpu_device.clone()
                    } else {
                        device.clone()
                    };
                    ActiveAccelerator::Gpu { device: chosen }
                } else {
                    ActiveAccelerator::Cpu
                }
            }
        }
    }

    fn prune_crashes(&mut self, now: Instant, window: Duration) {
        while let Some((ts, _)) = self.crashes.front() {
            if now.saturating_duration_since(*ts) > window {
                self.crashes.pop_front();
            } else {
                break;
            }
        }
    }
}

/// Thread-safe GPU-to-CPU crash fallback state machine.
pub struct AccelerationStateMachine {
    config: FallbackConfig,
    state: Mutex<InnerState>,
}

impl AccelerationStateMachine {
    /// Creates a new state machine using [FallbackConfig::default].
    pub fn new(
        preference: AccelerationPreference,
        gpu_available: bool,
        default_gpu_device: impl Into<String>,
    ) -> Self {
        Self::with_config(
            preference,
            gpu_available,
            default_gpu_device,
            FallbackConfig::default(),
        )
    }

    /// Creates a new state machine with an explicit [FallbackConfig].
    pub fn with_config(
        preference: AccelerationPreference,
        gpu_available: bool,
        default_gpu_device: impl Into<String>,
        config: FallbackConfig,
    ) -> Self {
        let mut inner = InnerState {
            preference,
            gpu_available,
            default_gpu_device: default_gpu_device.into(),
            active_backend: ActiveAccelerator::Cpu,
            fallback_active: false,
            fallback_reason: None,
            crashes: VecDeque::new(),
        };
        inner.active_backend = inner.preferred_backend();
        Self {
            config,
            state: Mutex::new(inner),
        }
    }

    /// Returns the currently active compute backend.
    pub fn active_backend(&self) -> ActiveAccelerator {
        let guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        guard.active_backend.clone()
    }

    /// Records a crash event at the current monotonic timestamp and evaluates fallback.
    pub fn record_crash(&self, kind: CrashKind) -> FallbackDecision {
        self.record_crash_at(kind, Instant::now())
    }

    /// Records a crash event at an explicit monotonic timestamp (useful for deterministic tests).
    pub fn record_crash_at(&self, kind: CrashKind, now: Instant) -> FallbackDecision {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        guard.prune_crashes(now, self.config.window);

        let previous_backend = guard.active_backend.clone();
        let reason_text = kind.reason_label();
        guard.crashes.push_back((now, kind));

        let total_crashes = u32::try_from(guard.crashes.len()).unwrap_or(u32::MAX);
        let fatal_gpu_crashes = u32::try_from(
            guard
                .crashes
                .iter()
                .filter(|(_, c)| c.is_fatal_gpu_error())
                .count(),
        )
        .unwrap_or(u32::MAX);

        let should_fallback = previous_backend.is_gpu()
            && (fatal_gpu_crashes >= self.config.fatal_gpu_threshold.max(1)
                || total_crashes >= self.config.worker_crash_threshold.max(1));

        if should_fallback {
            guard.active_backend = ActiveAccelerator::Cpu;
            guard.fallback_active = true;
            guard.fallback_reason = Some(reason_text.clone());
            tracing::warn!(
                previous = previous_backend.label(),
                crash_count = total_crashes,
                reason = %reason_text,
                "speech acceleration fell back from GPU to CPU"
            );
        }

        FallbackDecision {
            previous_backend,
            active_backend: guard.active_backend.clone(),
            fallback_triggered: should_fallback,
            reason: if should_fallback {
                Some(reason_text)
            } else {
                guard.fallback_reason.clone()
            },
            crash_count: total_crashes,
        }
    }

    /// Returns a serializable snapshot of the current fallback state.
    pub fn snapshot(&self) -> AccelerationSnapshot {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        guard.prune_crashes(Instant::now(), self.config.window);
        AccelerationSnapshot {
            preference: guard.preference.clone(),
            gpu_available: guard.gpu_available,
            active_backend: guard.active_backend.clone(),
            fallback_active: guard.fallback_active,
            fallback_reason: guard.fallback_reason.clone(),
            recent_crash_count: u32::try_from(guard.crashes.len()).unwrap_or(u32::MAX),
        }
    }

    /// Clears sticky fallback state and restores the preferred backend.
    pub fn reset_to_preferred(&self) -> ActiveAccelerator {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        guard.crashes.clear();
        guard.fallback_active = false;
        guard.fallback_reason = None;
        guard.active_backend = guard.preferred_backend();
        guard.active_backend.clone()
    }

    /// Updates the acceleration preference and recalculates the active backend.
    pub fn set_preference(&self, preference: AccelerationPreference) -> ActiveAccelerator {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        guard.preference = preference;
        guard.crashes.clear();
        guard.fallback_active = false;
        guard.fallback_reason = None;
        guard.active_backend = guard.preferred_backend();
        guard.active_backend.clone()
    }
}
