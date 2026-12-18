//! Why a peer's agent-origin write under the Pool's brain fence is refused before it runs, and
//! the peer RPC error it answers with (goat2-host-core `bot::pool_brain` re-exports it).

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
