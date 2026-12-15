//! Typed board errors and their wire body. Bodies carry ids and counters only, never another member's
//! text.

use goat2_contracts::{BoardEpoch, BoardErrorBody, BoardErrorCode, BoardEventId};

pub type BoardResult<T> = Result<T, BoardError>;

/// Why a board is open read-only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadOnlyReason {
    /// A record or snapshot was written by a newer build.
    FutureFormat,
    /// A complete journal record does not parse or breaks the position order.
    CorruptJournal { pos: u64 },
    /// state.json or plan.json failed its digest or does not parse.
    SnapshotCorrupt,
    /// A journal swap was interrupted in this process; the board must be reopened to finish it.
    InterruptedSwap,
}

impl std::fmt::Display for ReadOnlyReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::FutureFormat => f.write_str("written by a newer GOAT build"),
            Self::CorruptJournal { pos } => write!(f, "history is damaged after record {pos}"),
            Self::SnapshotCorrupt => f.write_str("the board snapshot failed its check"),
            Self::InterruptedSwap => {
                f.write_str("a history rewrite was interrupted; reopen the board")
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BoardError {
    #[error("no such board")]
    NotFound,
    #[error("the caller is not an active member of this board")]
    NotMember,
    #[error("not allowed: {0}")]
    Forbidden(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("text is {actual} bytes; at most {max} are allowed")]
    PayloadTooLarge { actual: usize, max: usize },
    #[error("attachment refused: {0}")]
    AttachmentRejected(String),
    #[error("this client request id was used with a different payload")]
    IdempotencyConflict { event_id: BoardEventId },
    #[error("the event this client request id made was compacted")]
    EventCompacted { event_id: BoardEventId, seq: u64 },
    #[error("history before seq {retained_from_seq} is no longer kept")]
    CursorExpired {
        retained_from_seq: u64,
        high_water: u64,
    },
    #[error("the cursor is past the newest event {high_water}")]
    CursorAhead { high_water: u64 },
    #[error("the board's history was reset; resync from the current epoch")]
    EpochMismatch {
        current_epoch: BoardEpoch,
        high_water: u64,
    },
    #[error("that event is from before this member joined")]
    HistoryBlocked,
    #[error("too many automatic replies in a row; a person has to step in")]
    HopLimit { hop: u32, max: u32 },
    #[error("members are replying to each other in a loop")]
    LoopDetected,
    #[error("wait before posting to the same member again")]
    Cooldown { retry_after_ms: u64 },
    #[error("too many posts; wait before posting again")]
    RateLimited { retry_after_ms: u64 },
    #[error("broadcast refused: {reason}")]
    BroadcastDenied {
        reason: String,
        retry_after_ms: Option<u64>,
    },
    #[error("the other member is already waiting on this caller")]
    CrossedDeadlock { existing_request_id: BoardEventId },
    #[error("the caller is already blocked on another board")]
    NestedWait,
    #[error("the plan changed; current revision is {current_revision}")]
    PlanConflict { current_revision: u64 },
    #[error("this membership was replaced by a newer join")]
    StaleMembership,
    #[error("the board was deleted")]
    Tombstoned,
    #[error("the board is read-only: {0}")]
    ReadOnly(ReadOnlyReason),
    #[error("another process holds this board")]
    Busy,
    #[error("storage error: {0}")]
    Io(String),
}

impl From<std::io::Error> for BoardError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.kind().to_string())
    }
}

impl BoardError {
    pub fn code(&self) -> BoardErrorCode {
        match self {
            Self::NotFound => BoardErrorCode::NotFound,
            Self::NotMember => BoardErrorCode::NotMember,
            Self::Forbidden(_) => BoardErrorCode::Forbidden,
            Self::InvalidInput(_) => BoardErrorCode::InvalidInput,
            Self::PayloadTooLarge { .. } => BoardErrorCode::PayloadTooLarge,
            Self::AttachmentRejected(_) => BoardErrorCode::AttachmentRejected,
            Self::IdempotencyConflict { .. } => BoardErrorCode::IdempotencyConflict,
            Self::EventCompacted { .. } => BoardErrorCode::EventCompacted,
            Self::CursorExpired { .. } => BoardErrorCode::CursorExpired,
            Self::CursorAhead { .. } => BoardErrorCode::CursorAhead,
            Self::EpochMismatch { .. } => BoardErrorCode::EpochMismatch,
            Self::HistoryBlocked => BoardErrorCode::HistoryBlocked,
            Self::HopLimit { .. } => BoardErrorCode::HopLimit,
            Self::LoopDetected => BoardErrorCode::LoopDetected,
            Self::Cooldown { .. } => BoardErrorCode::Cooldown,
            Self::RateLimited { .. } => BoardErrorCode::RateLimited,
            Self::BroadcastDenied { .. } => BoardErrorCode::BroadcastDenied,
            Self::CrossedDeadlock { .. } => BoardErrorCode::CrossedDeadlock,
            Self::NestedWait => BoardErrorCode::NestedWait,
            Self::PlanConflict { .. } => BoardErrorCode::PlanConflict,
            Self::StaleMembership => BoardErrorCode::StaleMembership,
            Self::Tombstoned => BoardErrorCode::Tombstoned,
            Self::ReadOnly(_) => BoardErrorCode::ReadOnly,
            Self::Busy => BoardErrorCode::Busy,
            Self::Io(_) => BoardErrorCode::Io,
        }
    }

    /// The wire body: code, message and the resync fields for this error.
    pub fn to_body(&self) -> BoardErrorBody {
        let mut body = BoardErrorBody::new(self.code(), self.to_string());
        match self {
            Self::IdempotencyConflict { event_id } => body.event_id = Some(event_id.clone()),
            Self::EventCompacted { event_id, .. } => body.event_id = Some(event_id.clone()),
            Self::CursorExpired {
                retained_from_seq,
                high_water,
            } => {
                body.retained_from_seq = Some(*retained_from_seq);
                body.high_water = Some(*high_water);
            }
            Self::CursorAhead { high_water } => body.high_water = Some(*high_water),
            Self::EpochMismatch {
                current_epoch,
                high_water,
            } => {
                body.current_epoch = Some(current_epoch.clone());
                body.high_water = Some(*high_water);
            }
            Self::Cooldown { retry_after_ms } | Self::RateLimited { retry_after_ms } => {
                body.retry_after_ms = Some(*retry_after_ms);
            }
            Self::BroadcastDenied { retry_after_ms, .. } => body.retry_after_ms = *retry_after_ms,
            Self::CrossedDeadlock {
                existing_request_id,
            } => body.existing_request_id = Some(existing_request_id.clone()),
            Self::PlanConflict { current_revision } => {
                body.current_revision = Some(*current_revision);
            }
            _ => {}
        }
        body
    }
}
