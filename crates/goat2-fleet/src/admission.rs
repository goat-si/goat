//! Target-side placement admission. Read the row and counts, call [admit], and write the result
//! in one transaction. Existing keys bypass limits so retries cannot become refusals.
//! Full or cordoned targets fence the key, preventing late starts and allowing a new attempt elsewhere.
//! See docs/parity/placement-refusal.md and v1 PlacementReservations.ts:181-227.

/// How long an admitted key's launch owner holds it before the sweep may fence it (v1 LEASE_MS, :10).
pub const LEASE_MS: u64 = 5 * 60 * 1000;
/// Maximum clock skew ahead of the target.
pub const FUTURE_MS: u64 = 10 * 60 * 1000;
/// Maximum age of a new key.
pub const ADMIT_WINDOW_MS: u64 = 25 * 24 * 60 * 60 * 1000;
/// Per-placer row limit, including settled rows until pruned.
pub const PLACER_BOUND: usize = 4096;
/// Pending limit when the target has no thread cap.
pub const DEFAULT_PENDING_LIMIT: usize = 256;

/// The control record supplies the key so a new sender can retry after failover.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PlacementKey {
    pub owner_key: String,
    pub attempt: u64,
    /// Original timestamp, unchanged on resend.
    pub issued_at_ms: u64,
    /// Mesh-wide log index of the entry that created this attempt.
    pub fence: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReservationState {
    /// Reserved until counted or fenced.
    Pending,
    /// The first message created a run.
    Counted,
    /// The launch can no longer start, even after owner loss.
    Fenced,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reservation {
    pub key: PlacementKey,
    /// First sender from the authenticated mesh session, used only for the per-placer limit.
    pub placer: String,
    /// Reusing the key with a different payload digest is a conflict.
    pub digest: String,
    pub state: ReservationState,
    pub thread_id: Option<String>,
    pub run_id: Option<String>,
    pub admitted_at_ms: u64,
    pub lease_until_ms: u64,
    pub reason: Option<String>,
    /// Capacity or cordon refusal stored with the fence.
    pub refused: Option<FencedRefusal>,
}

impl Reservation {
    /// Only a counted row with both IDs proves a start. Only a fence rules one out.
    pub fn answer(&self) -> TargetAnswer {
        match (self.state, &self.thread_id, &self.run_id) {
            (ReservationState::Counted, Some(thread_id), Some(run_id)) => TargetAnswer::Started {
                thread_id: thread_id.clone(),
                run_id: Some(run_id.clone()),
            },
            (ReservationState::Fenced, ..) => TargetAnswer::NotStarted {
                thread_id: self.thread_id.clone(),
                reason: self.reason.clone().unwrap_or_else(|| "fenced".to_owned()),
                refused: self.refused,
            },
            _ => TargetAnswer::Pending,
        }
    }
}

/// An unfenced refusal leaves the outcome unknown. An expired key may have started before pruning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdmitRefusal {
    Expired,
    Future,
    PlacerBound,
}

impl AdmitRefusal {
    pub fn classification(self) -> &'static str {
        match self {
            Self::PlacerBound => "placement_placer_bound",
            Self::Future => "placement_future",
            Self::Expired => "placement_expired",
        }
    }

    pub fn message(self) -> &'static str {
        match self {
            Self::PlacerBound => "This placer has too many unexpired placements on this machine.",
            Self::Future => "This placement key is from the future by this machine's clock.",
            Self::Expired => {
                "This placement key has expired here; its outcome is not known on this machine."
            }
        }
    }
}

/// A fenced key can never start on this target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FencedRefusal {
    /// The thread cap or default pending limit was reached.
    Full,
    Cordoned,
}

impl FencedRefusal {
    pub fn classification(self) -> &'static str {
        match self {
            Self::Full => "placement_full",
            Self::Cordoned => "placement_cordoned",
        }
    }

    pub fn message(self) -> &'static str {
        match self {
            Self::Full => "This machine is at its thread limit.",
            Self::Cordoned => "This machine is cordoned and takes no new placements.",
        }
    }
}

/// Only `Started` and `NotStarted` settle an attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TargetAnswer {
    Started {
        thread_id: String,
        run_id: Option<String>,
    },
    NotStarted {
        thread_id: Option<String>,
        reason: String,
        refused: Option<FencedRefusal>,
    },
    Refused(AdmitRefusal),
    Conflicting,
    Pending,
    StoreUnavailable(String),
    NoAnswer(String),
}

impl TargetAnswer {
    /// No classification for a start or a missing answer.
    pub fn classification(&self) -> Option<&'static str> {
        match self {
            Self::Started { .. } | Self::NoAnswer(_) => None,
            Self::NotStarted {
                refused: Some(refused),
                ..
            } => Some(refused.classification()),
            Self::NotStarted { .. } => Some("placement_not_started"),
            Self::Refused(refusal) => Some(refusal.classification()),
            Self::Conflicting => Some("placement_conflicting"),
            Self::Pending => Some("placement_pending"),
            Self::StoreUnavailable(_) => Some("placement_store_unavailable"),
        }
    }

    /// False only when this key provably never started here.
    pub fn may_have_started(&self) -> bool {
        match self {
            Self::NotStarted { .. } => false,
            Self::Refused(refusal) => *refusal == AdmitRefusal::Expired,
            _ => true,
        }
    }

    pub fn message(&self) -> String {
        match self {
            Self::Started { .. } => "started".to_owned(),
            Self::NotStarted {
                refused: Some(refused),
                ..
            } => refused.message().to_owned(),
            Self::NotStarted { reason, .. } => {
                format!("This placement did not start here: {reason}.")
            }
            Self::Refused(refusal) => refusal.message().to_owned(),
            Self::Conflicting => {
                "This placement key was already used here for a different launch.".to_owned()
            }
            Self::Pending => "This placement is still being launched here; retry the same key to learn its outcome.".to_owned(),
            Self::StoreUnavailable(_) => {
                "This machine cannot read its placement records now.".to_owned()
            }
            Self::NoAnswer(message) => message.clone(),
        }
    }
}

/// Read these counts and limits in the same transaction as the reservation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdmitContext {
    pub now_ms: u64,
    /// Keys at or below this timestamp may have lost their rows to pruning.
    pub watermark_ms: u64,
    pub placer_rows: usize,
    pub cordoned: bool,
    pub pending: usize,
    /// Running and queued threads.
    pub live: usize,
    pub max_threads: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdmitDecision {
    /// A new pending row to write; its launch may start.
    Admitted(Reservation),
    /// Same key and digest. Replay the stored answer without launching.
    Known(Reservation),
    /// Same key with a different digest. Never launch.
    Conflicting(Reservation),
    /// Persist the fence before reporting the refusal.
    RefusedFenced(Reservation),
    Refused(AdmitRefusal),
}

/// Look up the key across all senders. Take `placer` from the current mesh session.
pub fn admit(
    existing: Option<&Reservation>,
    key: PlacementKey,
    placer: &str,
    digest: &str,
    ctx: &AdmitContext,
) -> AdmitDecision {
    if let Some(row) = existing {
        return if row.digest == digest {
            AdmitDecision::Known(row.clone())
        } else {
            AdmitDecision::Conflicting(row.clone())
        };
    }
    let refuse = AdmitDecision::Refused;
    if key.issued_at_ms <= ctx.watermark_ms {
        return refuse(AdmitRefusal::Expired);
    }
    if key.issued_at_ms > ctx.now_ms.saturating_add(FUTURE_MS) {
        return refuse(AdmitRefusal::Future);
    }
    if key.issued_at_ms < ctx.now_ms.saturating_sub(ADMIT_WINDOW_MS) {
        return refuse(AdmitRefusal::Expired);
    }
    if ctx.placer_rows >= PLACER_BOUND {
        return refuse(AdmitRefusal::PlacerBound);
    }
    let full = match ctx.max_threads {
        None => ctx.pending >= DEFAULT_PENDING_LIMIT,
        Some(max) => ctx.pending.saturating_add(ctx.live) >= max as usize,
    };
    let row = |state, lease_until_ms, refused: Option<FencedRefusal>| Reservation {
        key,
        placer: placer.to_owned(),
        digest: digest.to_owned(),
        state,
        thread_id: None,
        run_id: None,
        admitted_at_ms: ctx.now_ms,
        lease_until_ms,
        reason: refused.map(|r| r.classification().to_owned()),
        refused,
    };
    let refused = if ctx.cordoned {
        Some(FencedRefusal::Cordoned)
    } else if full {
        Some(FencedRefusal::Full)
    } else {
        None
    };
    match refused {
        Some(r) => AdmitDecision::RefusedFenced(row(ReservationState::Fenced, ctx.now_ms, Some(r))),
        None => AdmitDecision::Admitted(row(
            ReservationState::Pending,
            ctx.now_ms.saturating_add(LEASE_MS),
            None,
        )),
    }
}

/// Host cordon and drain lifecycle state governing placement admission.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DrainState {
    #[default]
    Active,
    Cordoned,
    Draining,
    Drained,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrainTransitionError {
    AlreadyDrained,
    ActiveRunsRemaining { active_runs: u32 },
    NotDraining,
}

impl std::fmt::Display for DrainTransitionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AlreadyDrained => write!(f, "host is already drained"),
            Self::ActiveRunsRemaining { active_runs } => {
                write!(f, "cannot complete drain with {active_runs} active run(s)")
            }
            Self::NotDraining => write!(f, "host is not currently draining"),
        }
    }
}

impl std::error::Error for DrainTransitionError {}

impl DrainState {
    /// Canonical lowercase snake_case representation.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Cordoned => "cordoned",
            Self::Draining => "draining",
            Self::Drained => "drained",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "active" => Some(Self::Active),
            "cordoned" => Some(Self::Cordoned),
            "draining" => Some(Self::Draining),
            "drained" => Some(Self::Drained),
            _ => None,
        }
    }

    pub fn is_accepting_placements(self) -> bool {
        matches!(self, Self::Active)
    }

    /// True when new remote placements must be refused (`Cordoned`, `Draining`, or `Drained`).
    pub fn is_cordoned(self) -> bool {
        !self.is_accepting_placements()
    }

    /// Transition `Active -> Cordoned`; preserves `Cordoned`, `Draining`, and `Drained`.
    pub fn cordon(self) -> Self {
        match self {
            Self::Active => Self::Cordoned,
            other => other,
        }
    }

    /// Return any state to `Active`, resuming placement admission.
    pub fn uncordon(self) -> Self {
        Self::Active
    }

    /// Begin draining the host; settles immediately to `Drained` when no runs are active.
    pub fn begin_drain(self, active_runs: u32) -> Self {
        if active_runs == 0 {
            Self::Drained
        } else {
            Self::Draining
        }
    }

    /// Advance a `Draining` host to `Drained` once active runs drop to zero.
    pub fn observe_active_runs(self, active_runs: u32) -> Self {
        if self == Self::Draining && active_runs == 0 {
            Self::Drained
        } else {
            self
        }
    }

    /// Explicitly complete a drain, failing closed unless currently `Draining` with zero active runs.
    pub fn complete_drain(self, active_runs: u32) -> Result<Self, DrainTransitionError> {
        match self {
            Self::Drained => Err(DrainTransitionError::AlreadyDrained),
            Self::Active | Self::Cordoned => Err(DrainTransitionError::NotDraining),
            Self::Draining if active_runs > 0 => {
                Err(DrainTransitionError::ActiveRunsRemaining { active_runs })
            }
            Self::Draining => Ok(Self::Drained),
        }
    }
}

impl std::fmt::Display for DrainState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::str::FromStr for DrainState {
    type Err = &'static str;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s).ok_or("unknown drain state")
    }
}

/// Inactive hosts fence new keys with [FencedRefusal::Cordoned] and replay existing rows.
pub fn admit_with_drain_state(
    existing: Option<&Reservation>,
    key: PlacementKey,
    placer: &str,
    digest: &str,
    ctx: &AdmitContext,
    drain_state: DrainState,
) -> AdmitDecision {
    let mut effective = *ctx;
    effective.cordoned = effective.cordoned || drain_state.is_cordoned();
    admit(existing, key, placer, digest, &effective)
}

#[cfg(test)]
mod tests;
