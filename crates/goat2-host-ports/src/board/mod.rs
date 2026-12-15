//! Board port: what the host's MCP router and WebSocket handlers call to use a thread's board.
//!
//! The port speaks the wire types of `goat2_contracts::board`. The caller is always the authenticated
//! principal the host resolved (the person's session or the calling thread), never a field of the input.
//! The engine and its file store live in `goat2_board`; [StoreBoardService] serves this port from any
//! [goat2_board::store::BoardStore], and [HostBoardRuntime] is the one the host opens over its threads
//! folder. The engine types host crates need are re-exported here, so they reach the board through
//! this crate alone.

mod admission;
mod dispatch;
mod effects;
mod runtime;
mod store_service;

#[cfg(test)]
mod runtime_tests;
#[cfg(test)]
mod tests;

use async_trait::async_trait;
use goat2_contracts::{
    BoardAckInput, BoardAckResult, BoardErrorBody, BoardErrorCode, BoardId, BoardJoinInput,
    BoardJoinResult, BoardLeaveInput, BoardLeaveResult, BoardMembersInput, BoardMembersResult,
    BoardPlanReadInput, BoardPlanReadResult, BoardPlanUpdateInput, BoardPlanUpdateResult,
    BoardPostInput, BoardPostResult, BoardReadInput, BoardReadResult, BoardSummary, BoardWaitInput,
    BoardWaitResult,
};

pub use admission::{
    AttachmentBlobIndex, AttachmentHold, BoardAttachments, THREAD_BLOBS_DIR, ThreadBlobAttachments,
};
pub use dispatch::{BoardTool, dispatch_tool};
pub use effects::{BoardEffectHub, BoardEffectListenerId};
pub use goat2_board::AuthenticatedPrincipal as BoardCaller;
pub use goat2_board::delivery::DeliveryIntent;
pub use goat2_board::store::{BoardStore, FileBoardStore, PostOutcome, TombstoneOutcome};
pub use goat2_board::validate::{AdmittedAttachment, AttachmentAdmission, NoAttachments};
pub use goat2_board::{
    AuthenticatedPrincipal, BoardEffectiveWakePolicy, BoardError, BoardResult, Clock, FixedClock,
    SystemClock,
};
pub use runtime::HostBoardRuntime;
pub use store_service::{BoardEffects, StoreBoardService};

/// A refused board call, as the wire reports it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}", .body.message)]
pub struct BoardServiceError {
    pub body: Box<BoardErrorBody>,
}

impl BoardServiceError {
    pub fn new(code: BoardErrorCode, message: impl Into<String>) -> Self {
        Self {
            body: Box::new(BoardErrorBody::new(code, message)),
        }
    }

    pub fn code(&self) -> BoardErrorCode {
        self.body.code
    }
}

impl From<goat2_board::BoardError> for BoardServiceError {
    fn from(error: goat2_board::BoardError) -> Self {
        Self {
            body: Box::new(error.to_body()),
        }
    }
}

pub type BoardServiceResult<T> = Result<T, BoardServiceError>;

/// The board operations the host exposes (MCP `board.*` tools and WebSocket board actions).
#[async_trait]
pub trait BoardService: Send + Sync + 'static {
    /// The board's summary; None when the owner never created one (nothing is created). A thread that
    /// is not an active member is refused.
    async fn summary(
        &self,
        caller: &BoardCaller,
        board_id: &BoardId,
    ) -> BoardServiceResult<Option<BoardSummary>>;
    /// `board.read`.
    async fn read(
        &self,
        caller: &BoardCaller,
        input: BoardReadInput,
    ) -> BoardServiceResult<BoardReadResult>;
    /// `board.post`.
    async fn post(
        &self,
        caller: &BoardCaller,
        input: BoardPostInput,
    ) -> BoardServiceResult<BoardPostResult>;
    /// `board.wait`: ready events, or a parked waiter the host wakes later.
    async fn wait(
        &self,
        caller: &BoardCaller,
        input: BoardWaitInput,
    ) -> BoardServiceResult<BoardWaitResult>;
    /// `board.ack`.
    async fn ack(
        &self,
        caller: &BoardCaller,
        input: BoardAckInput,
    ) -> BoardServiceResult<BoardAckResult>;
    /// `board.members`.
    async fn members(
        &self,
        caller: &BoardCaller,
        input: BoardMembersInput,
    ) -> BoardServiceResult<BoardMembersResult>;
    /// `board.join`.
    async fn join(
        &self,
        caller: &BoardCaller,
        input: BoardJoinInput,
    ) -> BoardServiceResult<BoardJoinResult>;
    /// `board.leave`.
    async fn leave(
        &self,
        caller: &BoardCaller,
        input: BoardLeaveInput,
    ) -> BoardServiceResult<BoardLeaveResult>;
    /// `board.plan.read`.
    async fn plan_read(
        &self,
        caller: &BoardCaller,
        input: BoardPlanReadInput,
    ) -> BoardServiceResult<BoardPlanReadResult>;
    /// `board.plan.update`.
    async fn plan_update(
        &self,
        caller: &BoardCaller,
        input: BoardPlanUpdateInput,
    ) -> BoardServiceResult<BoardPlanUpdateResult>;
    /// Delete the board: writes stop, waiters and deliveries are cancelled, history stays read-only.
    async fn tombstone(&self, caller: &BoardCaller, board_id: &BoardId) -> BoardServiceResult<()>;
}
