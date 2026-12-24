//! The refusals and permits of the Pool's brain fence (goat2-host-core `bot::pool_brain`
//! re-exports them): how long a confirmed fence may be used, why the Pool's main bot may not write
//! from this machine, and why a peer's fenced write is refused here, with its peer RPC error.

use std::time::Instant;

/// How long a confirmed fence may be used: until either clock passes its deadline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BrainPermit {
    pub until: Instant,
    pub until_wall_ms: u64,
    /// The fence the quorum confirmed.
    pub fence: u64,
}

impl BrainPermit {
    /// Still good at these clocks.
    pub fn valid_at(&self, now: Instant, now_wall_ms: u64) -> bool {
        now < self.until && now_wall_ms < self.until_wall_ms
    }
}

/// Why the Pool's main bot may not reply or dispatch from this machine now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrainRefusal {
    /// This machine does not hold the brain; `holder` holds a live one, if anyone.
    NotHolder { holder: Option<String> },
    /// This machine's fence is stale or expired in the record (it slept; `holder` took over).
    Stale { holder: Option<String> },
    /// No quorum confirmed the fence in time, or the control record is not running.
    Unconfirmed(String),
    /// The confirmed fence's time ran out before the write (the machine paused or slept).
    Expired,
}

impl std::fmt::Display for BrainRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let elsewhere = |holder: &Option<String>| match holder {
            Some(h) => format!("{h} answers for the Pool's main bot now"),
            None => "no machine holds the Pool's brain right now".to_owned(),
        };
        match self {
            Self::NotHolder { holder } => write!(
                f,
                "not sent: this machine does not hold the Pool's brain; {}",
                elsewhere(holder)
            ),
            Self::Stale { holder } => write!(
                f,
                "not sent: this machine's brain lease ran out while it was asleep or offline; {}",
                elsewhere(holder)
            ),
            Self::Unconfirmed(why) => write!(
                f,
                "not sent: the Pool could not confirm this machine still answers for the main bot ({why})"
            ),
            Self::Expired => write!(
                f,
                "not sent: this machine paused after the Pool confirmed it answers for the main bot; try again"
            ),
        }
    }
}

/// Why a peer's agent-origin write is refused on this machine before it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PeerFenceRefusal {
    /// The fence names another machine than the Pen-proved sender.
    Mismatch { claimed: String },
    /// The Pool is off here: this machine cannot check the Pool's brain.
    PoolOff,
    /// No quorum answered, or this machine's control record is not running (retryable).
    Unverified(String),
    /// The record does not confirm the fence: the sender's lease ran out or another machine took
    /// the brain over (`holder`, if anyone holds it now).
    Fenced { holder: Option<String> },
}

impl PeerFenceRefusal {
    /// The error a peer RPC answers this refusal with: code, reason and whether a retry may help.
    pub fn wire(&self) -> (goat2_host_api::ErrorCode, &'static str, bool) {
        use goat2_host_api::ErrorCode;
        match self {
            Self::Mismatch { .. } => (ErrorCode::PermissionDenied, "brain_fence_mismatch", false),
            Self::PoolOff => (ErrorCode::FailedPrecondition, "brain_unverified", false),
            Self::Unverified(_) => (ErrorCode::Unavailable, "brain_unverified", true),
            Self::Fenced { .. } => (ErrorCode::FailedPrecondition, "brain_fenced", false),
        }
    }
}

impl std::fmt::Display for PeerFenceRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Mismatch { claimed } => write!(
                f,
                "nothing ran: the request carries the brain fence of {claimed}, not of the machine that sent it"
            ),
            Self::PoolOff => write!(
                f,
                "nothing ran: the Pool is off on this machine, so it cannot check the Pool's brain fence this request carries"
            ),
            Self::Unverified(why) => write!(
                f,
                "nothing ran: this machine could not confirm the sender still answers for the Pool's main bot ({why})"
            ),
            Self::Fenced { holder: Some(h) } => write!(
                f,
                "nothing ran: the sender's brain lease is no longer live; {h} answers for the Pool's main bot now"
            ),
            Self::Fenced { holder: None } => write!(
                f,
                "nothing ran: the sender's brain lease is no longer live and no machine holds the Pool's brain right now"
            ),
        }
    }
}

/// The refusal of a write that comes after its call's brain deadline.
pub fn deadline_refusal() -> crate::api::SurfaceResult {
    crate::api::SurfaceResult::err(
        crate::api::ErrorCode::FailedPrecondition,
        "brain_fenced",
        BrainRefusal::Expired.to_string(),
        false,
    )
}
