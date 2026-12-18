//! Host-core's side of `crate::bot::pool_brain` (goat2-host-bot): the refusals and permits of the
//! Pool's brain fence, the call deadline refusal (pure), and the fence checks.

use std::time::Instant;

use goat2_contracts::ThreadId;
use goat2_host_peer::rpc::PeerBrainFence;

use crate::core::Host;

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

// Pure, host-free: lives in goat2-host-ports (host-core-src-lines), kept at this path.
pub use goat2_host_ports::bot::peer_fence::PeerFenceRefusal;

/// Hook (right before the mutation of an MCP handler that waited since the router's check, with no
/// await between this and the write): refused once the brain deadline of the call this task runs
/// has passed (`goat2_host_ports::brain_deadline`); None when it has not or the call is not gated.
pub fn call_deadline_refusal() -> Option<crate::api::SurfaceResult> {
    goat2_host_ports::brain_deadline::call_brain_deadline_passed().then(deadline_refusal)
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

pub fn output_permit(host: &Host, thread: &ThreadId) -> Result<Option<BrainPermit>, BrainRefusal> {
    host.bot_runtime().output_permit(host, thread)
}

pub fn dispatch_fence(
    host: &Host,
    thread: &ThreadId,
) -> Result<Option<PeerBrainFence>, BrainRefusal> {
    host.bot_runtime().dispatch_fence(host, thread)
}
