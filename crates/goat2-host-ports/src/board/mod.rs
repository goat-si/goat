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
mod lifecycle;
mod outbound_alerts;
mod runtime;
mod store_service;

#[cfg(test)]
mod runtime_tests;
#[cfg(test)]
mod tests;

use async_trait::async_trait;
use goat2_contracts::{
    BoardAckInput, BoardAckResult, BoardChannelInput, BoardChannelResult, BoardErrorBody,
    BoardErrorCode, BoardId, BoardJoinInput, BoardJoinResult, BoardLeaveInput, BoardLeaveResult,
    BoardMembersInput, BoardMembersResult, BoardPlanReadInput, BoardPlanReadResult,
    BoardPlanUpdateInput, BoardPlanUpdateResult, BoardPostInput, BoardPostResult, BoardReadInput,
    BoardReadResult, BoardSummary, BoardWaitInput, BoardWaitResult,
};

pub use admission::{
    AttachmentBlobIndex, AttachmentHold, BoardAttachments, THREAD_BLOBS_DIR, ThreadBlobAttachments,
};
pub use dispatch::{BoardTool, dispatch_tool, live_members};
pub use effects::{BoardEffectHub, BoardEffectListenerId};
pub use goat2_board::AuthenticatedPrincipal as BoardCaller;
pub use goat2_board::delivery::DeliveryIntent;
pub use goat2_board::store::{BoardStore, FileBoardStore, PostOutcome, TombstoneOutcome};
pub use goat2_board::validate::{AdmittedAttachment, AttachmentAdmission, NoAttachments};
pub use goat2_board::{
    AuthenticatedPrincipal, BoardEffectiveWakePolicy, BoardError, BoardResult, BoardStallTracker,
    Clock, FixedClock, StallDecision, StallDiagnosis, StallMemberInfo, StallMonitorConfig,
    StallSnapshot, SystemClock, diagnose_stall,
};
pub use outbound_alerts::OutboundBoardAlerts;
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
    /// Shell-budgeted `board.read` capped at 24,000 UTF-8 bytes, prioritizing urgent/wake events
    /// and leaving overflow events unread with a continuation hint.
    async fn read_mail_batch(
        &self,
        caller: &BoardCaller,
        input: BoardReadInput,
    ) -> BoardServiceResult<goat2_board::BoardMailBatchResult> {
        let result = self.read(caller, input.clone()).await?;
        let after = input
            .after_seq
            .unwrap_or_else(|| result.events.first().map_or(0, |e| e.seq.saturating_sub(1)));
        goat2_board::pack_mail_batch(result, None, after, goat2_board::MAIL_BATCH_MAX_UTF8_BYTES)
            .map_err(BoardServiceError::from)
    }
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
    /// `board.channel`.
    async fn channel(
        &self,
        caller: &BoardCaller,
        input: BoardChannelInput,
    ) -> BoardServiceResult<BoardChannelResult>;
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

pub fn local_board_host(host: &dyn crate::api::WsHost) -> String {
    host.this_machine()
        .map(|m| m.name)
        .filter(|s| !s.trim().is_empty())
        .or_else(goat2_fleet::probe::hostname)
        .unwrap_or_else(goat2_fleet::label::machine_label)
}

/// Card state is live. Never persist it or expose machine labels across trust partitions.
pub fn enrich_members(
    host: &dyn crate::api::WsHost,
    result: &mut BoardMembersResult,
    external: bool,
) {
    use goat2_contracts::{BoardMemberStatus, BoardTrustPartition};
    let owner = result.board_id.owner_thread_id();
    let mut local = None;
    for member in &mut result.members {
        let card = host.store().card(&member.thread_key);
        if member.active
            && !member.muted
            && card.as_ref().is_some_and(|c| c.active_run_id.is_some())
        {
            member.status = Some(BoardMemberStatus::Working);
        }
        member.host_name = if external || member.trust_partition == BoardTrustPartition::External {
            None
        } else if card.is_some() {
            Some(local.get_or_insert_with(|| local_board_host(host)).clone())
        } else {
            owner
                .as_ref()
                .and_then(|o| host.board_peer_name(o, &member.thread_key))
                .or_else(|| member.host_name.take())
        };
    }
    for (entry, member) in result.roster.iter_mut().zip(&result.members) {
        debug_assert_eq!(entry.member_id, member.member_id);
        entry.host_name.clone_from(&member.host_name);
        if let Some(status) = member.status {
            entry.status = status;
        }
    }
}
