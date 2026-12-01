//! Target side of placed launches: whether this machine takes one more key (v1
//! apps/server/src/fleet/admission/PlacementReservations.ts:181-227 and PlacementAdmission.ts:84-89,
//! 124-140, 252 @ 916b5ccc1b2). Pure: the host reads the key's row and the counts in one
//! transaction, asks [admit], and writes the row it returns.
//!
//! The order is v1's: a key already seen is answered from its row before any limit (a retry never
//! turns into a refusal), then the watermark, the clock window, the per-placer bound, the cordon,
//! and last the capacity: this machine's own maxThreads against pending reservations plus the
//! running and queued work it already has.
//!
//! GOAT 2 difference (owner 2026-11-30, docs/parity/placement-refusal.md): a full or cordoned
//! refusal is fenced. The target writes a fenced row for the refused key, so the refusal is the
//! same authoritative "not started" a fenced launch gives: a late copy of that key is answered
//! from the row and can never start here, and the placer may send a new attempt elsewhere at once.
//! v1 wrote no row and its placer kept the attempt unknown, pinned to the full machine.

/// How long an admitted key's launch owner holds it before the sweep may fence it (v1 LEASE_MS, :10).
pub const LEASE_MS: u64 = 5 * 60 * 1000;
/// A key stamped further ahead of this machine's clock is refused as from the future (v1 :12).
pub const FUTURE_MS: u64 = 10 * 60 * 1000;
/// A key stamped longer ago is refused as expired (v1 ADMIT_WINDOW_MS, :13).
pub const ADMIT_WINDOW_MS: u64 = 25 * 24 * 60 * 60 * 1000;
/// Rows one placer may hold here, settled ones included until pruned (v1 PLACER_BOUND, :15).
pub const PLACER_BOUND: usize = 4096;
/// Pending reservations that make a machine without maxThreads full (v1 :16).
pub const DEFAULT_PENDING_LIMIT: usize = 256;

/// One placed launch's key, as sent and as the target stores it (v1 PlacementKey,
/// PlacementReservations.ts:23-30, and PlacementArgument, PlacementKey.ts:19-24).
///
/// GOAT 2 difference: no placer. v1 keyed a reservation by the sending machine too, because each
/// v1 placer kept its own attempt history. In GOAT 2 the attempt lives in the shared control record
/// and any machine may recover and resend it after a failover, so the key is the record's own
/// attempt identity: the same from every sender, and a resend from another machine finds the row
/// the first one left (docs/parity/placement-refusal.md).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PlacementKey {
    pub owner_key: String,
    pub attempt: u64,
    /// The control record's stamp when it created the attempt; every resend carries the same one.
    pub issued_at_ms: u64,
    /// Log index of the record entry that created the attempt (goat2-control Attempt.fence):
    /// unique across the mesh.
    pub fence: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReservationState {
    /// Admitted; its launch has not counted or been fenced yet.
    Pending,
    /// The first message created its run: started.
    Counted,
    /// Its launch ended without counting, or its owner was lost: never started.
    Fenced,
}

/// The target's row for one key (v1 Reservation, :34-45, without the process epoch the host keeps).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reservation {
    pub key: PlacementKey,
    /// The machine that first sent the key, from the mesh session (never from the payload); only
    /// the per-placer bound counts by it.
    pub placer: String,
    /// Digest of the launch payload; the same key with another digest is conflicting.
    pub digest: String,
    pub state: ReservationState,
    pub thread_id: Option<String>,
    pub run_id: Option<String>,
    pub admitted_at_ms: u64,
    pub lease_until_ms: u64,
    pub reason: Option<String>,
    /// Set when the row fences a key refused for capacity or cordon (GOAT 2 difference).
    pub refused: Option<FencedRefusal>,
}

impl Reservation {
    /// What this row tells the placer (v1 answerFromRow, PlacementAdmission.ts:84-89): started only
    /// when counted with its thread and run, not started only when fenced, otherwise pending.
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

/// Why a key not seen before is refused without a row (v1 AdmitRefusal, :47, less full and
/// cordoned): nothing was admitted for it, but nothing fences it either, so the placer keeps the
/// attempt unknown on this target (an expired key may even have started here before its row was
/// pruned).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdmitRefusal {
    Expired,
    Future,
    PlacerBound,
}

impl AdmitRefusal {
    /// The classification the placer receives (v1 PlacementLaunch.ts:106-125).
    pub fn classification(self) -> &'static str {
        match self {
            Self::PlacerBound => "placement_placer_bound",
            Self::Future => "placement_future",
            Self::Expired => "placement_expired",
        }
    }

    /// v1 PlacementLaunch.ts:106-125, verbatim.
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

/// A refusal the target fences with a row (GOAT 2 difference, see the module docs): the key can
/// never start here, so the attempt settles as not started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FencedRefusal {
    /// This machine's maxThreads (or the default pending limit) is reached.
    Full,
    Cordoned,
}

impl FencedRefusal {
    /// v1 PlacementLaunch.ts:94-105.
    pub fn classification(self) -> &'static str {
        match self {
            Self::Full => "placement_full",
            Self::Cordoned => "placement_cordoned",
        }
    }

    /// v1 PlacementLaunch.ts:94-105, verbatim.
    pub fn message(self) -> &'static str {
        match self {
            Self::Full => "This machine is at its thread limit.",
            Self::Cordoned => "This machine is cordoned and takes no new placements.",
        }
    }
}

/// What the target can say about one key (v1 PlacementAnswer, PlacementAdmission.ts:47-59), plus
/// NoAnswer for a send that got no answer at all. Only Started and NotStarted come from the key's
/// own row; every other answer leaves the outcome unknown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TargetAnswer {
    Started {
        thread_id: String,
        run_id: Option<String>,
    },
    NotStarted {
        thread_id: Option<String>,
        reason: String,
        /// Full or cordoned, fenced by the target's row.
        refused: Option<FencedRefusal>,
    },
    Refused(AdmitRefusal),
    Conflicting,
    Pending,
    StoreUnavailable(String),
    NoAnswer(String),
}

impl TargetAnswer {
    /// The classification the placer receives (v1 PlacementLaunch.ts:63-128); None for a start
    /// and for no answer at all.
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

    /// v1 mayHaveStarted (PlacementLaunch.ts:63-128): false only when the answer proves nothing
    /// started here for this key.
    pub fn may_have_started(&self) -> bool {
        match self {
            Self::NotStarted { .. } => false,
            Self::Refused(refusal) => *refusal == AdmitRefusal::Expired,
            _ => true,
        }
    }

    /// What the placer is told (v1 refusalForAnswer, PlacementLaunch.ts:63-128).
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

/// This machine's state when the key arrives, read in the same transaction as the key's row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdmitContext {
    pub now_ms: u64,
    /// Keys stamped at or below this were pruned here: their outcome is no longer known.
    pub watermark_ms: u64,
    /// Rows this key's placer holds here.
    pub placer_rows: usize,
    pub cordoned: bool,
    /// Pending reservations on this machine.
    pub pending: usize,
    /// Running and queued threads on this machine (v1 PlacementAdmission.ts:124-130).
    pub live: usize,
    /// This machine's own limit (v1 settings fleet.hosts.local.maxThreads,
    /// PlacementAdmission.ts:137-138); None when it sets none.
    pub max_threads: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdmitDecision {
    /// A new pending row to write; its launch may start.
    Admitted(Reservation),
    /// The key's row, same digest: answer from it, start nothing.
    Known(Reservation),
    /// The key's row with another digest: start nothing.
    Conflicting(Reservation),
    /// Full or cordoned: a fenced row to write and answer from (GOAT 2 difference).
    RefusedFenced(Reservation),
    Refused(AdmitRefusal),
}

/// v1 PlacementReservations.admit (:181-227). existing is the row stored for key, if any, whoever
/// sent it; placer is this sender, from the mesh session.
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

/// Errors returned when a [DrainState] transition cannot be satisfied.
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

    /// Parse a canonical snake_case drain state string.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "active" => Some(Self::Active),
            "cordoned" => Some(Self::Cordoned),
            "draining" => Some(Self::Draining),
            "drained" => Some(Self::Drained),
            _ => None,
        }
    }

    /// True only when the host may accept new remote placements.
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

/// Evaluate placement admission while enforcing a host's [DrainState].
/// Any non-active state (`Cordoned`, `Draining`, or `Drained`) fences new keys with
/// [FencedRefusal::Cordoned], while retries of existing keys continue to answer from their row.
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
