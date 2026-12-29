//! Resend only the original key and payload to the recorded target. An unknown attempt stays
//! pinned until that target confirms a start or a fence, or a person accepts possible duplication.
//! Full and cordoned targets fence refusals so a new attempt can run elsewhere immediately.
//! See docs/parity/placement-refusal.md and v1 PlacementPlacer.ts:330-412.

use std::cmp::Ordering;

use goat2_contracts::HostPressureLevel;
use serde_json::{Value, json};

use crate::admission::{DrainState, FencedRefusal, PlacementKey, TargetAnswer};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttemptState {
    Unknown,
    Started,
    NotStarted,
}

/// The control record's attempt with its owner key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedAttempt {
    pub owner_key: String,
    pub attempt: u64,
    pub issued_at_ms: u64,
    /// Log index that created the attempt.
    pub fence: u64,
    pub target: String,
    pub payload_json: String,
    pub state: AttemptState,
    pub thread_id: Option<String>,
    pub run_id: Option<String>,
    pub rerun_by: Option<String>,
}

impl RecordedAttempt {
    /// Derive the same key on every sender, including after failover.
    pub fn key(&self) -> PlacementKey {
        PlacementKey {
            owner_key: self.owner_key.clone(),
            attempt: self.attempt,
            issued_at_ms: self.issued_at_ms,
            fence: self.fence,
        }
    }

    fn send(self) -> Send {
        Send {
            key: self.key(),
            target: self.target,
            payload_json: self.payload_json,
        }
    }

    fn started(&self) -> PlacedOutcome {
        PlacedOutcome::Started {
            attempt: self.attempt,
            thread_id: self.thread_id.clone().unwrap_or_default(),
            run_id: self.run_id.clone(),
        }
    }
}

/// The control record retains the latest attempt for recovery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolution {
    Created(RecordedAttempt),
    Resend(RecordedAttempt),
    Started(RecordedAttempt),
    PinnedElsewhere(RecordedAttempt),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Send {
    pub target: String,
    pub key: PlacementKey,
    pub payload_json: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlacedOutcome {
    Started {
        attempt: u64,
        thread_id: String,
        run_id: Option<String>,
    },
    /// The target answered from its fenced row; the next attempt may go anywhere.
    NotStarted {
        attempt: u64,
        message: String,
        /// The target was full or cordoned: send the next attempt to another machine.
        refused: Option<FencedRefusal>,
    },
    /// Still unknown: retry this key on target later; nothing goes elsewhere meanwhile.
    Unknown {
        attempt: u64,
        target: String,
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlaceStep {
    Send(Send),
    Done(PlacedOutcome),
}

pub fn place(resolution: Resolution) -> PlaceStep {
    match resolution {
        Resolution::Created(a) | Resolution::Resend(a) => PlaceStep::Send(a.send()),
        Resolution::Started(a) => PlaceStep::Done(a.started()),
        Resolution::PinnedElsewhere(a) => PlaceStep::Done(pinned_elsewhere(&a)),
    }
}

fn pinned_elsewhere(a: &RecordedAttempt) -> PlacedOutcome {
    PlacedOutcome::Unknown {
        attempt: a.attempt,
        target: a.target.clone(),
        message: format!(
            "An earlier attempt on {} has an unknown outcome; nothing is sent elsewhere.",
            a.target
        ),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecoverStep {
    /// No attempt was ever recorded, so nothing was sent.
    NotSent,
    /// A person chose "Run again, it may duplicate"; the next attempt may start.
    RerunChosen {
        attempt: u64,
    },
    Done(PlacedOutcome),
    Send(Send),
}

/// Recover the owner's latest recorded attempt.
pub fn recover(latest: Option<RecordedAttempt>) -> RecoverStep {
    let Some(a) = latest else {
        return RecoverStep::NotSent;
    };
    match a.state {
        AttemptState::Started => RecoverStep::Done(a.started()),
        AttemptState::NotStarted => RecoverStep::Done(PlacedOutcome::NotStarted {
            attempt: a.attempt,
            message: "not started".to_owned(),
            refused: None,
        }),
        AttemptState::Unknown if a.rerun_by.is_some() => {
            RecoverStep::RerunChosen { attempt: a.attempt }
        }
        AttemptState::Unknown => RecoverStep::Send(a.send()),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordWrite {
    Started {
        owner_key: String,
        attempt: u64,
        thread_id: String,
        run_id: Option<String>,
    },
    /// thread_id is the idle thread the fenced launch left, kept for cleanup.
    NotStarted {
        owner_key: String,
        attempt: u64,
        thread_id: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settled {
    pub write: Option<RecordWrite>,
    pub outcome: PlacedOutcome,
}

/// Only `Started` or a fenced `NotStarted` changes the record.
/// All other answers leave the attempt unknown and pinned to this target.
pub fn settle(attempt: &RecordedAttempt, answer: TargetAnswer) -> Settled {
    let owner_key = attempt.owner_key.clone();
    match answer {
        TargetAnswer::Started { thread_id, run_id } => Settled {
            write: Some(RecordWrite::Started {
                owner_key,
                attempt: attempt.attempt,
                thread_id: thread_id.clone(),
                run_id: run_id.clone(),
            }),
            outcome: PlacedOutcome::Started {
                attempt: attempt.attempt,
                thread_id,
                run_id,
            },
        },
        TargetAnswer::NotStarted {
            ref thread_id,
            refused,
            ..
        } => Settled {
            write: Some(RecordWrite::NotStarted {
                owner_key,
                attempt: attempt.attempt,
                thread_id: thread_id.clone(),
            }),
            outcome: PlacedOutcome::NotStarted {
                attempt: attempt.attempt,
                message: answer.message(),
                refused,
            },
        },
        other => Settled {
            write: None,
            outcome: PlacedOutcome::Unknown {
                attempt: attempt.attempt,
                target: attempt.target.clone(),
                message: other.message(),
            },
        },
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacementProvider {
    pub instance_id: String,
    pub driver: String,
    pub active: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlacementCandidate {
    /// `None` for the local host, `Some(id)` for a remote machine.
    pub host_key: Option<String>,
    pub reachable: bool,
    pub compatible: bool,
    pub drain_state: DrainState,
    pub pressure_level: Option<HostPressureLevel>,
    pub load_per_core: Option<f64>,
    pub running: u32,
    pub pending: u32,
    /// Admitted runs including parked runs, plus workspace preparations. Defaults to zero.
    pub heavy_slots: u32,
    pub max_threads: Option<u32>,
    pub memory_free_ratio: Option<f64>,
    pub disk_available_bytes: Option<u64>,
    pub platform_os: Option<String>,
    pub providers: Vec<PlacementProvider>,
    pub relayed: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlacementRequirements {
    pub platform: Option<String>,
    pub provider_instance_id: Option<String>,
    pub driver: Option<String>,
    pub min_disk_bytes: Option<u64>,
    pub prefer_direct: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlacementExclusionReason {
    Unreachable,
    Incompatible,
    Cordoned,
    Draining,
    Drained,
    CriticalPressure,
    AtCapacity,
    InsufficientDisk,
    PlatformMismatch,
    MissingProviderInstance,
    MissingDriver,
}

impl PlacementExclusionReason {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Unreachable => "unreachable",
            Self::Incompatible => "incompatible",
            Self::Cordoned => "cordoned",
            Self::Draining => "draining",
            Self::Drained => "drained",
            Self::CriticalPressure => "critical_pressure",
            Self::AtCapacity => "at_capacity",
            Self::InsufficientDisk => "insufficient_disk",
            Self::PlatformMismatch => "platform_mismatch",
            Self::MissingProviderInstance => "missing_provider_instance",
            Self::MissingDriver => "missing_driver",
        }
    }
}

/// A candidate excluded from placement together with all failing checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedCandidate {
    pub host_key: Option<String>,
    pub reasons: Vec<PlacementExclusionReason>,
}

/// An eligible candidate ranked from best (`rank == 1`) to worst.
#[derive(Debug, Clone, PartialEq)]
pub struct RankedCandidate {
    pub rank: usize,
    pub host_key: Option<String>,
    pub score: f64,
    pub pressure_level: Option<HostPressureLevel>,
    pub load_per_core: Option<f64>,
    pub running: u32,
    /// Runs the machine's scheduler is holding in its admission queue (HostAdmission.waiting).
    pub pending: u32,
    pub heavy_slots: u32,
    pub relayed: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlacementRanking {
    pub recommended: Option<Option<String>>,
    pub eligible: Vec<RankedCandidate>,
    pub skipped: Vec<SkippedCandidate>,
}

/// Count each skipped candidate under every applicable reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoEligibleHost {
    pub candidates: usize,
    /// Reason counts in [PlacementExclusionReason] declaration order, zero counts left out.
    pub reasons: Vec<(PlacementExclusionReason, usize)>,
}

impl NoEligibleHost {
    pub const CODE: &'static str = "no_eligible_host";
}

impl PlacementRanking {
    pub fn no_eligible_host(&self) -> Option<NoEligibleHost> {
        if !self.eligible.is_empty() {
            return None;
        }
        let mut reasons: Vec<(PlacementExclusionReason, usize)> = Vec::new();
        for reason in self.skipped.iter().flat_map(|s| s.reasons.iter()) {
            match reasons.iter_mut().find(|(r, _)| r == reason) {
                Some((_, n)) => *n += 1,
                None => reasons.push((*reason, 1)),
            }
        }
        reasons.sort_by_key(|(r, _)| *r as u8);
        Some(NoEligibleHost {
            candidates: self.skipped.len(),
            reasons,
        })
    }

    /// Shared by `machine.placement` and `host.status`. A null recommendation means local.
    /// If absent, `noEligibleHost` supplies the refusal code, candidate count and reason counts.
    pub fn to_json(&self) -> serde_json::Map<String, Value> {
        let eligible: Vec<Value> = self
            .eligible
            .iter()
            .map(|r| {
                json!({
                    "rank": r.rank,
                    "host": r.host_key,
                    "score": r.score,
                    "pressure": r.pressure_level,
                    "loadPerCore": r.load_per_core,
                    "running": r.running,
                    "waiting": r.pending,
                    "heavySlots": r.heavy_slots,
                    "relayed": r.relayed,
                })
            })
            .collect();
        let skipped: Vec<Value> = self
            .skipped
            .iter()
            .map(|s| {
                let reasons: Vec<&'static str> = s.reasons.iter().map(|r| r.as_str()).collect();
                json!({ "host": s.host_key, "reasons": reasons })
            })
            .collect();
        let mut out = serde_json::Map::new();
        if let Some(rec) = &self.recommended {
            out.insert("recommended".into(), json!(rec));
        }
        out.insert("eligible".into(), Value::Array(eligible));
        out.insert("skipped".into(), Value::Array(skipped));
        if let Some(none) = self.no_eligible_host() {
            let reasons: serde_json::Map<String, Value> = none
                .reasons
                .iter()
                .map(|(reason, n)| (reason.as_str().to_owned(), json!(n)))
                .collect();
            out.insert(
                "noEligibleHost".into(),
                json!({ "code": NoEligibleHost::CODE, "candidates": none.candidates, "reasons": reasons }),
            );
        }
        out
    }
}

fn platform_matches(actual: &str, wanted: &str) -> bool {
    let norm = |s: &str| match s.trim().to_ascii_lowercase().as_str() {
        "darwin" | "mac" | "osx" => "macos".to_owned(),
        "win32" | "win" => "windows".to_owned(),
        other => other.to_owned(),
    };
    norm(actual) == norm(wanted)
}

fn pressure_rank(level: Option<&HostPressureLevel>) -> u8 {
    match level {
        Some(HostPressureLevel::Ok) | None => 0,
        Some(HostPressureLevel::Elevated) | Some(HostPressureLevel::Unknown(_)) => 1,
        Some(HostPressureLevel::Critical) => 2,
    }
}

fn normalized_load(load: Option<f64>) -> f64 {
    load.filter(|v| v.is_finite() && *v >= 0.0).unwrap_or(0.5)
}

/// Use CPU busy fraction when the host has no load average, as on Windows.
pub fn cpu_as_load(sample: &goat2_contracts::HostSample) -> f64 {
    f64::from(sample.cpu_percent.min(100)) / 100.0
}

fn normalized_memory_free(ratio: Option<f64>) -> f64 {
    ratio
        .filter(|v| v.is_finite())
        .map(|v| v.clamp(0.0, 1.0))
        .unwrap_or(0.0)
}

/// Rank by queued work plus the larger of running and heavy slots. Parked runs affect ranking
/// but release scheduler slots, so fixed caps count only running and pending work.
fn busy(candidate: &PlacementCandidate) -> u32 {
    candidate
        .running
        .max(candidate.heavy_slots)
        .saturating_add(candidate.pending)
}

fn candidate_score(candidate: &PlacementCandidate, prefer_direct: bool) -> f64 {
    let p_penalty = match pressure_rank(candidate.pressure_level.as_ref()) {
        0 => 0.0,
        1 => 25.0,
        _ => 60.0,
    };
    let relay_penalty = if prefer_direct && candidate.relayed {
        10.0
    } else {
        0.0
    };
    let load_penalty = normalized_load(candidate.load_per_core).clamp(0.0, 4.0) * 10.0;
    let running_penalty = busy(candidate).min(20) as f64 * 1.5;
    let mem_bonus = normalized_memory_free(candidate.memory_free_ratio) * 5.0;
    let raw = (100.0 - p_penalty - relay_penalty - load_penalty - running_penalty + mem_bonus)
        .clamp(0.0, 100.0);
    (raw * 100.0).round() / 100.0
}

/// Exclude candidates that fail requirements and rank the rest deterministically.
pub fn score_and_rank_candidates(
    candidates: &[PlacementCandidate],
    reqs: &PlacementRequirements,
) -> PlacementRanking {
    struct Eligible<'a> {
        candidate: &'a PlacementCandidate,
        pressure: u8,
        relayed_penalty: bool,
        load: f64,
        mem_free: f64,
        score: f64,
    }

    let mut eligible: Vec<Eligible<'_>> = Vec::new();
    let mut skipped: Vec<SkippedCandidate> = Vec::new();

    for candidate in candidates {
        let mut reasons = Vec::new();
        if !candidate.reachable {
            reasons.push(PlacementExclusionReason::Unreachable);
        }
        if !candidate.compatible {
            reasons.push(PlacementExclusionReason::Incompatible);
        }
        match candidate.drain_state {
            DrainState::Active => {}
            DrainState::Cordoned => reasons.push(PlacementExclusionReason::Cordoned),
            DrainState::Draining => reasons.push(PlacementExclusionReason::Draining),
            DrainState::Drained => reasons.push(PlacementExclusionReason::Drained),
        }
        if matches!(candidate.pressure_level, Some(HostPressureLevel::Critical)) {
            reasons.push(PlacementExclusionReason::CriticalPressure);
        }
        if let Some(max) = candidate.max_threads
            && candidate.running.saturating_add(candidate.pending) >= max
        {
            reasons.push(PlacementExclusionReason::AtCapacity);
        }
        if let Some(min_disk) = reqs.min_disk_bytes
            && min_disk > 0
            && candidate
                .disk_available_bytes
                .is_none_or(|avail| avail < min_disk)
        {
            reasons.push(PlacementExclusionReason::InsufficientDisk);
        }
        if let Some(want_os) = reqs.platform.as_deref().filter(|s| !s.trim().is_empty())
            && !candidate
                .platform_os
                .as_deref()
                .is_some_and(|os| platform_matches(os, want_os))
        {
            reasons.push(PlacementExclusionReason::PlatformMismatch);
        }
        if let Some(want_id) = reqs
            .provider_instance_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            && !candidate
                .providers
                .iter()
                .any(|p| p.active && p.instance_id == want_id)
        {
            reasons.push(PlacementExclusionReason::MissingProviderInstance);
        }
        if let Some(want_driver) = reqs.driver.as_deref().filter(|s| !s.trim().is_empty())
            && !candidate
                .providers
                .iter()
                .any(|p| p.active && p.driver.eq_ignore_ascii_case(want_driver))
        {
            reasons.push(PlacementExclusionReason::MissingDriver);
        }

        if reasons.is_empty() {
            eligible.push(Eligible {
                candidate,
                pressure: pressure_rank(candidate.pressure_level.as_ref()),
                relayed_penalty: reqs.prefer_direct && candidate.relayed,
                load: normalized_load(candidate.load_per_core),
                mem_free: normalized_memory_free(candidate.memory_free_ratio),
                score: candidate_score(candidate, reqs.prefer_direct),
            });
        } else {
            skipped.push(SkippedCandidate {
                host_key: candidate.host_key.clone(),
                reasons,
            });
        }
    }

    eligible.sort_by(|a, b| {
        // Even a lightly loaded host may queue work. Prefer shorter queues without excluding any.
        a.candidate
            .pending
            .cmp(&b.candidate.pending)
            .then_with(|| a.pressure.cmp(&b.pressure))
            .then_with(|| a.relayed_penalty.cmp(&b.relayed_penalty))
            .then_with(|| a.load.partial_cmp(&b.load).unwrap_or(Ordering::Equal))
            .then_with(|| busy(a.candidate).cmp(&busy(b.candidate)))
            .then_with(|| {
                b.mem_free
                    .partial_cmp(&a.mem_free)
                    .unwrap_or(Ordering::Equal)
            })
            .then_with(|| {
                b.candidate
                    .disk_available_bytes
                    .cmp(&a.candidate.disk_available_bytes)
            })
            .then_with(|| a.candidate.host_key.cmp(&b.candidate.host_key))
    });

    let ranked: Vec<RankedCandidate> = eligible
        .into_iter()
        .enumerate()
        .map(|(idx, item)| RankedCandidate {
            rank: idx + 1,
            host_key: item.candidate.host_key.clone(),
            score: item.score,
            pressure_level: item.candidate.pressure_level.clone(),
            load_per_core: item.candidate.load_per_core,
            running: item.candidate.running,
            pending: item.candidate.pending,
            heavy_slots: item.candidate.heavy_slots,
            relayed: item.candidate.relayed,
        })
        .collect();

    let recommended = ranked.first().map(|r| r.host_key.clone());

    PlacementRanking {
        recommended,
        eligible: ranked,
        skipped,
    }
}

#[cfg(test)]
mod tests;
