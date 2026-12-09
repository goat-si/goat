//! Placer side of placed launches (v1 apps/server/src/fleet/admission/PlacementPlacer.ts:30-41,
//! 330-412 and PlacementAttempts.ts:9-48, 117-125 @ 916b5ccc1b2, design §11 "Unknown outcomes and
//! new attempts"), as pure steps the host runs against the control record (goat2-control
//! Command::PlacementResolve / PlacementStarted / PlacementNotStarted / PlacementRunAgain).
//!
//! An attempt has one key and one target, both fixed when the record creates it: the key is the
//! owner, the attempt number and the record's stamp; the target is the machine the record pinned.
//! Every send of the attempt carries that key and the payload exactly as first recorded, to that
//! target only. An unknown attempt stays pinned to its target until the target answers from its
//! own row (started, or not started from its fenced row) or a person chooses "Run again, it may
//! duplicate"; it is never re-run anywhere silently.
//!
//! GOAT 2 difference (owner 2026-11-30, docs/parity/placement-refusal.md): a full or cordoned
//! machine fences the refused key (admission::FencedRefusal), so that answer is a not started and
//! frees a new attempt on another machine at once. Only an answer never received (timeout, lost
//! connection, pending, conflicting, unreadable store) or an unfenced refusal keeps the attempt
//! unknown on its target. v1 kept a full or cordoned attempt unknown and pinned.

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

/// One attempt as the control record holds it: goat2-control state::Attempt plus its owner key
/// (the host maps it; goat2-fleet knows only goat2-contracts).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedAttempt {
    pub owner_key: String,
    pub attempt: u64,
    pub issued_at_ms: u64,
    /// Log index of the record entry that created it (goat2-control Attempt.fence).
    pub fence: u64,
    pub target: String,
    /// The launch exactly as first recorded.
    pub payload_json: String,
    pub state: AttemptState,
    pub thread_id: Option<String>,
    pub run_id: Option<String>,
    pub rerun_by: Option<String>,
}

impl RecordedAttempt {
    /// The attempt's key: from the record alone, so every machine that sends it sends the same one.
    pub fn key(&self) -> PlacementKey {
        PlacementKey {
            owner_key: self.owner_key.clone(),
            attempt: self.attempt,
            issued_at_ms: self.issued_at_ms,
            fence: self.fence,
        }
    }

    /// This attempt's own key, payload and target (v1 sendRemote/sendLocal, PlacementPlacer.ts:205-206, 283).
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

/// The record's answer to PlacementResolve (goat2-control state::Resolved; v1 Resolved,
/// PlacementAttempts.ts:39-49, without Pruned: the record never drops the latest attempt).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolution {
    Created(RecordedAttempt),
    Resend(RecordedAttempt),
    Started(RecordedAttempt),
    PinnedElsewhere(RecordedAttempt),
}

/// One send: an attempt's own key and recorded payload, to its own target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Send {
    pub target: String,
    pub key: PlacementKey,
    pub payload_json: String,
}

/// What a placer may conclude about one attempt (v1 PlacedOutcome, PlacementPlacer.ts:30-41).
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

/// v1 placeRemote / placeLocal after resolve (PlacementPlacer.ts:369-387).
pub fn place(resolution: Resolution) -> PlaceStep {
    match resolution {
        Resolution::Created(a) | Resolution::Resend(a) => PlaceStep::Send(a.send()),
        Resolution::Started(a) => PlaceStep::Done(a.started()),
        Resolution::PinnedElsewhere(a) => PlaceStep::Done(pinned_elsewhere(&a)),
    }
}

/// v1 pinnedElsewhere (PlacementPlacer.ts:351-358).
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

/// What a lookup of an earlier launch learns (v1 RecoveredOutcome, PlacementPlacer.ts:62-67).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecoverStep {
    /// No attempt was ever recorded, so nothing was sent.
    NotSent,
    /// A person chose "Run again, it may duplicate"; the next attempt may start.
    RerunChosen {
        attempt: u64,
    },
    Done(PlacedOutcome),
    /// Unknown: only its own key, to its own target, may answer it.
    Send(Send),
}

/// v1 recover (PlacementPlacer.ts:391-412) on the owner's latest attempt from the record.
pub fn recover(latest: Option<RecordedAttempt>) -> RecoverStep {
    let Some(a) = latest else {
        return RecoverStep::NotSent;
    };
    match a.state {
        AttemptState::Started => RecoverStep::Done(a.started()),
        // The record keeps no last answer (v1 lastAnswer ?? "not started").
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

/// The record write an answer calls for: goat2-control PlacementStarted / PlacementNotStarted.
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

/// The target's answer to one send of attempt (v1 sendRemote :232-264, sendLocal :294-327).
/// Only started and the fenced not started (a full or cordoned refusal included, GOAT 2
/// difference) change the record; anything else leaves the attempt unknown and pinned to its
/// target (§11 rule 7, :254).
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

/// Provider availability entry attached to a [PlacementCandidate].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacementProvider {
    pub instance_id: String,
    pub driver: String,
    pub active: bool,
}

/// Candidate host metrics and state evaluated for remote or local placement.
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
    /// Heavy-work slots the machine holds (HostSample.heavySlots: admitted runs, parked ones
    /// included, plus workspace preparations); 0 when the machine reports none.
    pub heavy_slots: u32,
    pub max_threads: Option<u32>,
    pub memory_free_ratio: Option<f64>,
    pub disk_available_bytes: Option<u64>,
    pub platform_os: Option<String>,
    pub providers: Vec<PlacementProvider>,
    pub relayed: bool,
}

/// Caller requirements used to filter and rank placement candidates.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlacementRequirements {
    pub platform: Option<String>,
    pub provider_instance_id: Option<String>,
    pub driver: Option<String>,
    pub min_disk_bytes: Option<u64>,
    pub prefer_direct: bool,
}

/// Fail-closed reason why a candidate was excluded from placement.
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
    /// Canonical lowercase snake_case reason code.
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

/// Full result of scoring and ranking placement candidates.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacementRanking {
    pub recommended: Option<Option<String>>,
    pub eligible: Vec<RankedCandidate>,
    pub skipped: Vec<SkippedCandidate>,
}

/// Why a ranking recommends no machine: every candidate was skipped, with how many candidates
/// each exclusion reason hit (a candidate with two reasons counts under both).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoEligibleHost {
    pub candidates: usize,
    /// Reason counts in [PlacementExclusionReason] declaration order, zero counts left out.
    pub reasons: Vec<(PlacementExclusionReason, usize)>,
}

impl NoEligibleHost {
    /// Stable machine-readable code for the refusal.
    pub const CODE: &'static str = "no_eligible_host";
}

impl PlacementRanking {
    /// The structured refusal when no candidate is eligible; None when one is recommended.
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

    /// The placement answer both `machine.placement` and `host.status {placement}` give:
    /// `recommended` (absent when none, null for the local host), `eligible` in rank order with
    /// their held heavy slots, `skipped` with every reason, and `noEligibleHost` (`code`,
    /// `candidates`, per-reason counts) when nothing is eligible.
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

/// The load placement ranks a host by when it reports no load average (Windows has none): its
/// whole-host CPU busy share, 0 to 1, so a busy Windows PC does not rank as half loaded whatever
/// it does (lane goat2_fleet_macos_memory_pressure review).
pub fn cpu_as_load(sample: &goat2_contracts::HostSample) -> f64 {
    f64::from(sample.cpu_percent.min(100)) / 100.0
}

fn normalized_memory_free(ratio: Option<f64>) -> f64 {
    ratio
        .filter(|v| v.is_finite())
        .map(|v| v.clamp(0.0, 1.0))
        .unwrap_or(0.0)
}

/// Work a candidate already carries, for ranking: its running runs or the heavy-work slots it
/// holds, whichever is larger (heavy slots also count parked runs and workspace preparations),
/// plus the runs its scheduler holds in the admission queue (P4-17: a hold during restart recovery
/// or an update, or a pressure hold, queues new runs while running and load stay low).
/// The fixed-cap check stays on running + pending: the target's scheduler frees a parked run's
/// slot, so parked work does not fill `max_runs` there.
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

/// Filter candidates fail-closed against health, drain, capacity, disk, platform, provider, and
/// driver requirements, then rank eligible hosts deterministically.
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
        // A machine whose scheduler already queues new runs is saturated: heavy work sent there
        // waits whatever its load or pressure (elevated pressure does not hold admission; critical
        // is excluded above), so it ranks after every machine without a queue, the shortest queue
        // first. Never an exclusion: when every machine queues, one still takes the work.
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
