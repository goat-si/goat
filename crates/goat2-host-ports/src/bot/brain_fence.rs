//! The refusals and permits of the Pool's brain fence (goat2-host-core `bot::pool_brain`
//! re-exports them): how long a confirmed fence may be used, why the Pool's main bot may not write
//! from this machine, and why a peer's fenced write is refused here, with its peer RPC error.

use std::time::Instant;

/// Reasons a lease check names when no leader of the Hub confirms this machine. The text a person
/// reads is chosen by them, so both sides share the words.
pub const HUB_NO_LEADER: &str = "no Hub leader with a fresh quorum";
pub const HUB_NO_ANSWER: &str = "the Hub leader did not confirm the lease in time";

/// Why this machine's bots take no message now, for a person. A client can tell the causes apart by
/// their words (moving, unavailable, locked), so each text says only its own.
pub const HUB_MOVING: &str =
    "The Hub is moving to another computer. Try again when the transfer ends.";
pub const HUB_AWAY: &str = "The Hub is unavailable: it did not confirm that this computer may answer. Keep your computers online and retry.";
pub const HUB_LOCKED: &str = "The Hub is locked on this computer: its bots stay frozen until it finishes joining. Keep your computers online and retry.";
pub const HUB_REFUSED: &str =
    "The Hub could not accept this message. Check the connection and retry.";

/// What this machine sees of its Hub when a message is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HubNow {
    /// The record does not run here, or it has no leader with a quorum.
    Away,
    /// The bots here are closed until this machine joined.
    Locked,
    /// A move is prepared or not installed yet.
    Moving,
    Ready,
}

impl HubNow {
    /// The text for a person. A ready Hub can still have refused: `why` knows a leader that did not
    /// answer in time.
    pub fn refusal(self, why: &str) -> &'static str {
        match self {
            Self::Away => HUB_AWAY,
            Self::Locked => HUB_LOCKED,
            Self::Moving => HUB_MOVING,
            Self::Ready if why.contains(HUB_NO_LEADER) || why.contains(HUB_NO_ANSWER) => HUB_AWAY,
            Self::Ready => HUB_REFUSED,
        }
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;

    /// Clients that do not receive the refusal's reason tell the causes apart by these words.
    #[test]
    fn each_cause_has_its_own_words() {
        let no_answer = BrainRefusal::Unconfirmed(HUB_NO_ANSWER.into()).to_string();
        for (text, own) in [
            (HubNow::Locked.refusal(""), ["locked", "frozen"]),
            (HubNow::Moving.refusal(""), ["moving", "transfer"]),
            (HubNow::Away.refusal(""), ["unavailable", "did not confirm"]),
            (
                HubNow::Ready.refusal(&no_answer),
                ["unavailable", "did not confirm"],
            ),
        ] {
            assert!(text.contains("Hub"), "{text}");
            for word in [
                "locked",
                "frozen",
                "moving",
                "transfer",
                "unavailable",
                "did not confirm",
            ] {
                assert_eq!(text.contains(word), own.contains(&word), "{word}: {text}");
            }
        }
        assert_eq!(
            HubNow::Ready.refusal("Hub writes still active"),
            HUB_REFUSED
        );
    }
}
