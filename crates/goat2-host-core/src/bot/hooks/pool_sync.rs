//! Host-core's side of `crate::bot::pool_sync` (goat2-host-bot): the refusals of a pushed replica and
//! of a push, and the receiver remote dispatch calls.

use goat2_contracts::pool_replica::{PoolReplica, PoolReplicaAck};
use serde::{Deserialize, Serialize};

use crate::api::ErrorCode;
use crate::core::Host;

/// The (fence, seq) of a replica.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Mark {
    pub fence: u64,
    pub seq: u64,
}

/// Why a pushed replica is not kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplicaRefusal {
    /// The Pool is off here.
    PoolOff,
    /// Outside the replica's bounds.
    Invalid(String),
    /// The replica names another machine than the Pen-proved sender.
    Mismatch { claimed: String },
    /// This machine's journal names no Pool main bot yet.
    NoMain,
    /// The replica is of another bot than the Pool's main bot this machine knows.
    WrongBot { expected: String },
    /// Older than a fence this machine has seen (a newer primary answered since, maybe this one).
    Fenced { floor: u64 },
    /// Not newer than the replica this machine holds.
    Stale { held: Mark },
    /// The record does not confirm the fence is the sender's live lease.
    NotLive { holder: Option<String> },
    /// No quorum answered or the control record is not running (retryable).
    Unverified(String),
    /// The replica file cannot be read or written here.
    Io(String),
}

impl ReplicaRefusal {
    /// The wire error of the refusal: code, reason, retryable.
    pub fn wire(&self) -> (ErrorCode, &'static str, bool) {
        match self {
            Self::PoolOff => (ErrorCode::FailedPrecondition, "pool_off", false),
            Self::Invalid(_) => (ErrorCode::InvalidRequest, "invalid_replica", false),
            Self::Mismatch { .. } => (ErrorCode::PermissionDenied, "replica_mismatch", false),
            Self::NoMain => (ErrorCode::FailedPrecondition, "pool_main_unknown", true),
            Self::WrongBot { .. } => (ErrorCode::FailedPrecondition, "replica_wrong_bot", false),
            Self::Fenced { .. } | Self::NotLive { .. } => {
                (ErrorCode::FailedPrecondition, "brain_fenced", false)
            }
            Self::Stale { .. } => (ErrorCode::FailedPrecondition, "replica_stale", false),
            Self::Unverified(_) => (ErrorCode::Unavailable, "brain_unverified", true),
            Self::Io(_) => (ErrorCode::Internal, "replica_unwritten", true),
        }
    }
}

impl std::fmt::Display for ReplicaRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PoolOff => write!(f, "not kept: the Pool is off on this machine"),
            Self::Invalid(why) => write!(f, "not kept: {why}"),
            Self::Mismatch { claimed } => write!(
                f,
                "not kept: the replica names {claimed}, not the machine that sent it"
            ),
            Self::NoMain => write!(
                f,
                "not kept: this machine does not know the Pool's main bot yet"
            ),
            Self::WrongBot { expected } => write!(
                f,
                "not kept: the replica is not of the Pool's main bot ({expected})"
            ),
            Self::Fenced { floor } => write!(
                f,
                "not kept: this machine has seen a newer brain lease (fence {floor}) than the replica's"
            ),
            Self::Stale { held } => write!(
                f,
                "not kept: this machine holds a replica as new or newer (fence {}, seq {})",
                held.fence, held.seq
            ),
            Self::NotLive { holder: Some(h) } => write!(
                f,
                "not kept: the sender's brain lease is no longer live; {h} answers for the Pool's main bot now"
            ),
            Self::NotLive { holder: None } => {
                write!(f, "not kept: the sender's brain lease is no longer live")
            }
            Self::Unverified(why) => write!(
                f,
                "not kept: this machine could not confirm the sender's brain lease ({why})"
            ),
            Self::Io(why) => write!(f, "not kept: the replica file failed here ({why})"),
        }
    }
}

/// Why a push did not reach or was not kept by a desktop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PushError {
    /// The desktop does not advertise `pool.replica/1`.
    TooOld,
    /// It refused the replica ([`ReplicaRefusal::wire`] reason).
    Refused {
        reason: String,
        message: String,
        retryable: bool,
    },
    /// No answer.
    Unreachable(String),
}

pub(crate) async fn receive(
    host: &Host,
    peer: &str,
    replica: PoolReplica,
) -> Result<PoolReplicaAck, ReplicaRefusal> {
    host.bot_runtime()
        .receive_replica(host, peer, replica)
        .await
}

/// Pushes `replica` to one Pen member (`mcp::remote_dispatch`'s `pool_replica_push` call), for the
/// bot services' replication.
pub async fn push_replica(
    host: &Host,
    device_id: &str,
    replica: &PoolReplica,
    wait: std::time::Duration,
) -> Result<PoolReplicaAck, PushError> {
    crate::mcp::remote_dispatch::pool_replica_push_rpc(host, device_id, replica, wait).await
}
