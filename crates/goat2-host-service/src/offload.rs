//! Deterministic, policy-driven overload host thread offload planner.
//!
//! When a source host is under `elevated` or `critical` pressure, [`plan_overload_offload`]
//! evaluates peer candidates fail-closed against reachability, compatibility, drain state,
//! pressure, slot capacity, free disk space, relay protection, and explicit exclusions, then
//! selects a healthier peer only when it clears a configurable health margin over the source
//! host (preventing ping-pong offload oscillation).

use std::collections::{BTreeSet, HashSet};

use goat2_contracts::HostPressureLevel;
use goat2_fleet::admission::DrainState;
use serde::{Deserialize, Serialize};

const DEFAULT_FALLBACK_LOAD_PER_CORE: f64 = 1.0;
const LOAD_SATURATION_PER_CORE: f64 = 4.0;
const DISK_SCORE_CAP_GB: f64 = 200.0;
const MAX_SCORE_BPS: i64 = 10_000;

mod drain_state_serde {
    use goat2_fleet::admission::DrainState;
    use serde::{Deserialize, Deserializer, Serializer, de};

    pub fn serialize<S>(state: &DrainState, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(state.as_str())
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<DrainState, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        DrainState::parse(&raw)
            .ok_or_else(|| de::Error::custom(format!("unknown drain state: {raw}")))
    }
}

/// Live pressure, slot occupancy, load, and disk snapshot for a host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OffloadHostSnapshot {
    pub host_id: String,
    pub pressure: HostPressureLevel,
    pub running: u32,
    pub max_slots: u32,
    pub load_per_core: Option<f64>,
    pub free_gb: Option<f64>,
}

/// Candidate peer host considered for thread offload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OffloadCandidate {
    pub host: OffloadHostSnapshot,
    pub reachable: bool,
    pub compatible: bool,
    #[serde(with = "drain_state_serde")]
    pub drain_state: DrainState,
    pub relayed: bool,
    pub relay_protected: bool,
}

/// Policy thresholds and guardrails controlling overload offload decisions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OffloadPolicy {
    pub enabled: bool,
    pub trigger_on_elevated: bool,
    pub allow_elevated_targets: bool,
    pub min_free_gb: f64,
    pub min_health_margin: f64,
    pub prefer_direct: bool,
    pub allow_relayed: bool,
    pub excluded_hosts: BTreeSet<String>,
}

impl Default for OffloadPolicy {
    fn default() -> Self {
        Self {
            enabled: true,
            trigger_on_elevated: true,
            allow_elevated_targets: true,
            min_free_gb: 15.0,
            min_health_margin: 15.0,
            prefer_direct: true,
            allow_relayed: true,
            excluded_hosts: BTreeSet::new(),
        }
    }
}

/// Fail-closed reason why a candidate peer was excluded from offload eligibility.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CandidateExclusionReason {
    InvalidHostId,
    InvalidTelemetry,
    SelfHost,
    DuplicateHost,
    ExplicitlyExcluded,
    RelayProtected,
    RelayedDisallowed,
    Unreachable,
    Incompatible,
    Cordoned,
    Draining,
    Drained,
    CriticalPressure,
    ElevatedPressureDisallowed,
    UnknownPressure,
    AtCapacity,
    InsufficientDisk,
}

impl CandidateExclusionReason {
    /// Canonical lowercase snake_case reason code.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InvalidHostId => "invalid_host_id",
            Self::InvalidTelemetry => "invalid_telemetry",
            Self::SelfHost => "self_host",
            Self::DuplicateHost => "duplicate_host",
            Self::ExplicitlyExcluded => "explicitly_excluded",
            Self::RelayProtected => "relay_protected",
            Self::RelayedDisallowed => "relayed_disallowed",
            Self::Unreachable => "unreachable",
            Self::Incompatible => "incompatible",
            Self::Cordoned => "cordoned",
            Self::Draining => "draining",
            Self::Drained => "drained",
            Self::CriticalPressure => "critical_pressure",
            Self::ElevatedPressureDisallowed => "elevated_pressure_disallowed",
            Self::UnknownPressure => "unknown_pressure",
            Self::AtCapacity => "at_capacity",
            Self::InsufficientDisk => "insufficient_disk",
        }
    }
}

/// Candidate excluded during offload planning along with all failing checks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkippedOffloadCandidate {
    pub host_id: String,
    pub reasons: Vec<CandidateExclusionReason>,
}

/// Machine-readable metrics computed for either the source or selected target host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OffloadHostMetrics {
    pub host_id: String,
    pub pressure: HostPressureLevel,
    pub running: u32,
    pub max_slots: u32,
    pub headroom_ratio: f64,
    pub load_per_core: Option<f64>,
    pub free_gb: Option<f64>,
    pub health_score: f64,
}

/// Recommendation to offload a new or idle thread to a healthier peer host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OffloadRecommendation {
    pub target_host_id: String,
    pub reason: String,
    pub source_metrics: OffloadHostMetrics,
    pub target_metrics: OffloadHostMetrics,
    pub health_margin: f64,
    pub target_relayed: bool,
    pub eligible_peer_count: usize,
    pub skipped: Vec<SkippedOffloadCandidate>,
}

/// Structured fail-closed reason why the planner decided to keep work local.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "code",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum StayReason {
    PolicyDisabled {
        message: String,
    },
    InvalidPolicy {
        message: String,
    },
    InvalidSourceSnapshot {
        message: String,
    },
    SourceNotOverloaded {
        source_pressure: HostPressureLevel,
        source_score: f64,
        message: String,
    },
    NoCandidates {
        source_score: f64,
        message: String,
    },
    AllPeersUnhealthy {
        source_score: f64,
        skipped: Vec<SkippedOffloadCandidate>,
        message: String,
    },
    InsufficientHealthMargin {
        source_score: f64,
        best_candidate_id: String,
        best_candidate_score: f64,
        observed_margin: f64,
        required_margin: f64,
        skipped: Vec<SkippedOffloadCandidate>,
        message: String,
    },
}

impl StayReason {
    /// Canonical lowercase snake_case reason code.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::PolicyDisabled { .. } => "policy_disabled",
            Self::InvalidPolicy { .. } => "invalid_policy",
            Self::InvalidSourceSnapshot { .. } => "invalid_source_snapshot",
            Self::SourceNotOverloaded { .. } => "source_not_overloaded",
            Self::NoCandidates { .. } => "no_candidates",
            Self::AllPeersUnhealthy { .. } => "all_peers_unhealthy",
            Self::InsufficientHealthMargin { .. } => "insufficient_health_margin",
        }
    }

    /// Human-readable explanation suitable for UI/MCP diagnostics.
    #[must_use]
    pub fn message(&self) -> &str {
        match self {
            Self::PolicyDisabled { message }
            | Self::InvalidPolicy { message }
            | Self::InvalidSourceSnapshot { message }
            | Self::SourceNotOverloaded { message, .. }
            | Self::NoCandidates { message, .. }
            | Self::AllPeersUnhealthy { message, .. }
            | Self::InsufficientHealthMargin { message, .. } => message,
        }
    }
}

/// Output of [`plan_overload_offload`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "decision", content = "details", rename_all = "snake_case")]
pub enum OffloadDecision {
    Offload(OffloadRecommendation),
    StayLocal(StayReason),
}

impl OffloadDecision {
    /// Returns `true` when the planner recommends offloading to a peer.
    #[must_use]
    pub fn is_offload(&self) -> bool {
        matches!(self, Self::Offload(_))
    }

    /// Returns the recommended target host id, if any.
    #[must_use]
    pub fn target_host_id(&self) -> Option<&str> {
        match self {
            Self::Offload(rec) => Some(&rec.target_host_id),
            Self::StayLocal(_) => None,
        }
    }

    /// Returns a human-readable summary of the decision.
    #[must_use]
    pub fn summary(&self) -> &str {
        match self {
            Self::Offload(rec) => &rec.reason,
            Self::StayLocal(reason) => reason.message(),
        }
    }
}

fn is_valid_host_id(id: &str) -> bool {
    !id.is_empty() && id.trim() == id && !id.chars().any(char::is_control)
}

fn is_valid_optional_non_negative(value: Option<f64>) -> bool {
    match value {
        None => true,
        Some(v) => v.is_finite() && v >= 0.0,
    }
}

fn compute_headroom_ratio(running: u32, max_slots: u32) -> f64 {
    if max_slots == 0 {
        0.0
    } else {
        f64::from(max_slots.saturating_sub(running)) / f64::from(max_slots)
    }
}

fn round_two_decimals(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn bps_to_score(bps: i64) -> f64 {
    bps as f64 / 100.0
}

/// Deterministic composite health score in integer basis points (`0..=10_000`, representing
/// `0.00..=100.00`) so margin comparisons avoid IEEE-754 drift.
fn compute_health_score_bps(
    snapshot: &OffloadHostSnapshot,
    relayed: bool,
    prefer_direct: bool,
) -> i64 {
    let pressure_base = match snapshot.pressure {
        HostPressureLevel::Ok => 45.0,
        HostPressureLevel::Elevated => 20.0,
        HostPressureLevel::Critical => 0.0,
        HostPressureLevel::Unknown(_) => 10.0,
    };
    let headroom = compute_headroom_ratio(snapshot.running, snapshot.max_slots);
    let headroom_pts = headroom * 30.0;

    let load = snapshot
        .load_per_core
        .unwrap_or(DEFAULT_FALLBACK_LOAD_PER_CORE);
    let load_pts = (1.0 - (load / LOAD_SATURATION_PER_CORE).clamp(0.0, 1.0)) * 15.0;

    let free_gb = snapshot.free_gb.unwrap_or(0.0);
    let disk_pts = (free_gb / DISK_SCORE_CAP_GB).clamp(0.0, 1.0) * 5.0;

    let direct_pts = if prefer_direct && !relayed { 5.0 } else { 0.0 };
    let total = (pressure_base + headroom_pts + load_pts + disk_pts + direct_pts).clamp(0.0, 100.0);
    (total * 100.0).round() as i64
}

fn build_host_metrics(snapshot: &OffloadHostSnapshot, score_bps: i64) -> OffloadHostMetrics {
    OffloadHostMetrics {
        host_id: snapshot.host_id.clone(),
        pressure: snapshot.pressure.clone(),
        running: snapshot.running,
        max_slots: snapshot.max_slots,
        headroom_ratio: round_two_decimals(compute_headroom_ratio(
            snapshot.running,
            snapshot.max_slots,
        )),
        load_per_core: snapshot.load_per_core,
        free_gb: snapshot.free_gb,
        health_score: bps_to_score(score_bps),
    }
}

fn pressure_tier_rank(level: &HostPressureLevel) -> u8 {
    match level {
        HostPressureLevel::Ok => 0,
        HostPressureLevel::Elevated => 1,
        HostPressureLevel::Unknown(_) => 2,
        HostPressureLevel::Critical => 3,
    }
}

fn pressure_label(level: &HostPressureLevel) -> &str {
    match level {
        HostPressureLevel::Ok => "ok",
        HostPressureLevel::Elevated => "elevated",
        HostPressureLevel::Critical => "critical",
        HostPressureLevel::Unknown(raw) => raw.as_str(),
    }
}

struct EvaluatedCandidate<'a> {
    candidate: &'a OffloadCandidate,
    pressure_rank: u8,
    headroom_ratio: f64,
    score_bps: i64,
    margin_bps: i64,
}

impl EvaluatedCandidate<'_> {
    fn cmp_preference(&self, other: &Self, prefer_direct: bool) -> std::cmp::Ordering {
        let self_load_key = self.candidate.host.load_per_core.unwrap_or(f64::INFINITY);
        let other_load_key = other.candidate.host.load_per_core.unwrap_or(f64::INFINITY);
        let self_disk_key = self.candidate.host.free_gb.unwrap_or(-1.0);
        let other_disk_key = other.candidate.host.free_gb.unwrap_or(-1.0);
        let self_relayed_key = prefer_direct && self.candidate.relayed;
        let other_relayed_key = prefer_direct && other.candidate.relayed;

        self.pressure_rank
            .cmp(&other.pressure_rank)
            .then_with(|| other.score_bps.cmp(&self.score_bps))
            .then_with(|| other.headroom_ratio.total_cmp(&self.headroom_ratio))
            .then_with(|| self_load_key.total_cmp(&other_load_key))
            .then_with(|| other_disk_key.total_cmp(&self_disk_key))
            .then_with(|| self_relayed_key.cmp(&other_relayed_key))
            .then_with(|| {
                self.candidate
                    .host
                    .host_id
                    .cmp(&other.candidate.host.host_id)
            })
    }
}

/// Plans whether an overloaded source host should offload a new or idle thread to a healthier peer.
#[must_use]
pub fn plan_overload_offload(
    source: &OffloadHostSnapshot,
    candidates: &[OffloadCandidate],
    policy: &OffloadPolicy,
) -> OffloadDecision {
    if !policy.enabled {
        return OffloadDecision::StayLocal(StayReason::PolicyDisabled {
            message: "Overload offload is disabled by policy.".to_owned(),
        });
    }
    if !policy.min_free_gb.is_finite()
        || policy.min_free_gb < 0.0
        || !policy.min_health_margin.is_finite()
        || policy.min_health_margin < 0.0
    {
        return OffloadDecision::StayLocal(StayReason::InvalidPolicy {
            message: "Offload policy thresholds must be finite and non-negative.".to_owned(),
        });
    }
    if !is_valid_host_id(&source.host_id)
        || !is_valid_optional_non_negative(source.load_per_core)
        || !is_valid_optional_non_negative(source.free_gb)
    {
        return OffloadDecision::StayLocal(StayReason::InvalidSourceSnapshot {
            message: "Source host snapshot has an invalid host id or non-finite telemetry."
                .to_owned(),
        });
    }

    let source_score_bps = compute_health_score_bps(source, false, policy.prefer_direct);
    let source_score = bps_to_score(source_score_bps);

    let source_overloaded = match &source.pressure {
        HostPressureLevel::Critical => true,
        HostPressureLevel::Elevated => policy.trigger_on_elevated,
        HostPressureLevel::Ok | HostPressureLevel::Unknown(_) => false,
    };
    if !source_overloaded {
        return OffloadDecision::StayLocal(StayReason::SourceNotOverloaded {
            source_pressure: source.pressure.clone(),
            source_score,
            message: format!(
                "Source host '{}' pressure '{}' does not trigger offload.",
                source.host_id,
                pressure_label(&source.pressure)
            ),
        });
    }

    if candidates.is_empty() {
        return OffloadDecision::StayLocal(StayReason::NoCandidates {
            source_score,
            message: "No peer candidates are available for offload.".to_owned(),
        });
    }

    let required_margin_bps = if policy.min_health_margin > 100.0 {
        MAX_SCORE_BPS + 1
    } else {
        (policy.min_health_margin * 100.0).round() as i64
    };

    let mut seen_ids = HashSet::new();
    let mut eligible: Vec<EvaluatedCandidate<'_>> = Vec::new();
    let mut skipped: Vec<SkippedOffloadCandidate> = Vec::new();

    for candidate in candidates {
        let mut reasons = Vec::new();
        let host_id = &candidate.host.host_id;

        if !is_valid_host_id(host_id) {
            reasons.push(CandidateExclusionReason::InvalidHostId);
        } else {
            if host_id == &source.host_id {
                reasons.push(CandidateExclusionReason::SelfHost);
            }
            if !seen_ids.insert(host_id.as_str()) {
                reasons.push(CandidateExclusionReason::DuplicateHost);
            }
            if policy.excluded_hosts.contains(host_id) {
                reasons.push(CandidateExclusionReason::ExplicitlyExcluded);
            }
        }

        let telemetry_ok = is_valid_optional_non_negative(candidate.host.load_per_core)
            && is_valid_optional_non_negative(candidate.host.free_gb);
        if !telemetry_ok {
            reasons.push(CandidateExclusionReason::InvalidTelemetry);
        }

        if candidate.relay_protected {
            reasons.push(CandidateExclusionReason::RelayProtected);
        }
        if candidate.relayed && !policy.allow_relayed {
            reasons.push(CandidateExclusionReason::RelayedDisallowed);
        }
        if !candidate.reachable {
            reasons.push(CandidateExclusionReason::Unreachable);
        }
        if !candidate.compatible {
            reasons.push(CandidateExclusionReason::Incompatible);
        }

        match candidate.drain_state {
            DrainState::Active => {}
            DrainState::Cordoned => reasons.push(CandidateExclusionReason::Cordoned),
            DrainState::Draining => reasons.push(CandidateExclusionReason::Draining),
            DrainState::Drained => reasons.push(CandidateExclusionReason::Drained),
        }

        match &candidate.host.pressure {
            HostPressureLevel::Ok => {}
            HostPressureLevel::Elevated => {
                if !policy.allow_elevated_targets {
                    reasons.push(CandidateExclusionReason::ElevatedPressureDisallowed);
                }
            }
            HostPressureLevel::Critical => {
                reasons.push(CandidateExclusionReason::CriticalPressure);
            }
            HostPressureLevel::Unknown(_) => {
                reasons.push(CandidateExclusionReason::UnknownPressure);
            }
        }

        if candidate.host.max_slots == 0 || candidate.host.running >= candidate.host.max_slots {
            reasons.push(CandidateExclusionReason::AtCapacity);
        }

        if policy.min_free_gb > 0.0
            && candidate
                .host
                .free_gb
                .is_none_or(|gb| !gb.is_finite() || gb < policy.min_free_gb)
        {
            reasons.push(CandidateExclusionReason::InsufficientDisk);
        }

        if !reasons.is_empty() {
            skipped.push(SkippedOffloadCandidate {
                host_id: host_id.clone(),
                reasons,
            });
            continue;
        }

        let score_bps =
            compute_health_score_bps(&candidate.host, candidate.relayed, policy.prefer_direct);
        let headroom_ratio =
            compute_headroom_ratio(candidate.host.running, candidate.host.max_slots);
        eligible.push(EvaluatedCandidate {
            candidate,
            pressure_rank: pressure_tier_rank(&candidate.host.pressure),
            headroom_ratio,
            score_bps,
            margin_bps: score_bps - source_score_bps,
        });
    }

    if eligible.is_empty() {
        return OffloadDecision::StayLocal(StayReason::AllPeersUnhealthy {
            source_score,
            skipped,
            message: "All peer candidates failed offload eligibility checks; staying local."
                .to_owned(),
        });
    }

    let eligible_peer_count = eligible.len();

    // Filter by minimum health margin BEFORE ranking so a lower-scoring `ok` peer below the
    // hysteresis margin cannot mask a qualifying `elevated` peer when elevated targets are allowed.
    let mut margin_passing: Vec<&EvaluatedCandidate<'_>> = eligible
        .iter()
        .filter(|e| e.margin_bps >= required_margin_bps)
        .collect();

    if margin_passing.is_empty() {
        eligible.sort_by(|a, b| {
            b.score_bps
                .cmp(&a.score_bps)
                .then_with(|| a.cmp_preference(b, policy.prefer_direct))
        });
        let Some(best) = eligible.first() else {
            return OffloadDecision::StayLocal(StayReason::AllPeersUnhealthy {
                source_score,
                skipped,
                message: "No eligible peer available for offload.".to_owned(),
            });
        };
        let best_score = bps_to_score(best.score_bps);
        let observed_margin = bps_to_score(best.margin_bps);
        return OffloadDecision::StayLocal(StayReason::InsufficientHealthMargin {
            source_score,
            best_candidate_id: best.candidate.host.host_id.clone(),
            best_candidate_score: best_score,
            observed_margin,
            required_margin: policy.min_health_margin,
            skipped,
            message: format!(
                "Best peer '{}' scored {best_score:.2} (margin {observed_margin:.2} < required {:.2}); staying local to avoid oscillation.",
                best.candidate.host.host_id, policy.min_health_margin
            ),
        });
    }

    margin_passing.sort_by(|a, b| a.cmp_preference(b, policy.prefer_direct));
    let Some(winner) = margin_passing.first() else {
        return OffloadDecision::StayLocal(StayReason::AllPeersUnhealthy {
            source_score,
            skipped,
            message: "No eligible peer available for offload.".to_owned(),
        });
    };

    let health_margin = bps_to_score(winner.margin_bps);
    let source_metrics = build_host_metrics(source, source_score_bps);
    let target_metrics = build_host_metrics(&winner.candidate.host, winner.score_bps);
    let reason = format!(
        "Offload from '{}' ({}, score {:.2}) to '{}' ({}, score {:.2}, margin +{:.2}, {}).",
        source.host_id,
        pressure_label(&source.pressure),
        source_metrics.health_score,
        winner.candidate.host.host_id,
        pressure_label(&winner.candidate.host.pressure),
        target_metrics.health_score,
        health_margin,
        if winner.candidate.relayed {
            "relayed"
        } else {
            "direct"
        }
    );

    OffloadDecision::Offload(OffloadRecommendation {
        target_host_id: winner.candidate.host.host_id.clone(),
        reason,
        source_metrics,
        target_metrics,
        health_margin,
        target_relayed: winner.candidate.relayed,
        eligible_peer_count,
        skipped,
    })
}

#[cfg(test)]
#[path = "offload_tests.rs"]
mod tests;
