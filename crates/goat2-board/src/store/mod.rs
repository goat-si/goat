//! Board storage interface and file-format primitives.

mod closing;
mod file;
mod handle;
pub mod journal;
pub mod layout;
mod ops;
mod ops_admin;
mod ops_read_wait;
pub mod records;
pub mod snapshot;

pub use closing::ClosedBoard;
pub use file::FileBoardStore;
pub use ops::DEFAULT_WAIT_TIMEOUT_MS;

use goat2_contracts::*;

use crate::delivery::DeliveryIntent;
use crate::error::BoardResult;
use crate::principal::AuthenticatedPrincipal;
use crate::validate::AttachmentAdmission;
use crate::wake::BoardEffectiveWakePolicy;

/// Committed event and work the host should dispatch after commit.
#[derive(Debug, Clone)]
pub struct PostOutcome {
    pub result: BoardPostResult,
    pub deliveries: Vec<DeliveryIntent>,
    pub woken: Vec<(BoardWaiterView, ThreadId)>,
    pub wake_owner: bool,
}

/// Durable work cancelled when a board is tombstoned.
#[derive(Debug, Clone)]
pub struct TombstoneOutcome {
    pub cancelled_waiters: Vec<BoardWaiterId>,
    pub cancelled_deliveries: usize,
}

/// Cumulative work counters for inspecting store performance.
#[derive(Debug, Clone, Copy, Default)]
pub struct StoreStats {
    pub journal_records_decoded: u64,
    pub events_scanned_for_reads: u64,
    pub members_visited: u64,
}

/// Live counters behind [StoreStats].
#[derive(Debug, Default)]
pub struct StatsCounters {
    pub journal_records_decoded: std::sync::atomic::AtomicU64,
    pub events_scanned_for_reads: std::sync::atomic::AtomicU64,
    pub members_visited: std::sync::atomic::AtomicU64,
}

impl StatsCounters {
    pub fn snapshot(&self) -> StoreStats {
        use std::sync::atomic::Ordering::Relaxed;
        StoreStats {
            journal_records_decoded: self.journal_records_decoded.load(Relaxed),
            events_scanned_for_reads: self.events_scanned_for_reads.load(Relaxed),
            members_visited: self.members_visited.load(Relaxed),
        }
    }
}

/// Synchronous board operations; the host provides asynchronous execution at its boundary.
pub trait BoardStore: Send + Sync {
    fn create_board(
        &self,
        owner: &ThreadId,
        partition: BoardTrustPartition,
        wake: BoardEffectiveWakePolicy,
    ) -> BoardResult<BoardSummary>;
    fn summary(&self, board: &BoardId) -> BoardResult<Option<BoardSummary>>;
    fn read(
        &self,
        caller: &AuthenticatedPrincipal,
        input: &BoardReadInput,
    ) -> BoardResult<BoardReadResult>;
    fn read_mail_batch(
        &self,
        caller: &AuthenticatedPrincipal,
        input: &BoardReadInput,
    ) -> BoardResult<crate::mail_batch::BoardMailBatchResult> {
        let result = self.read(caller, input)?;
        let after = input
            .after_seq
            .unwrap_or_else(|| result.events.first().map_or(0, |e| e.seq.saturating_sub(1)));
        crate::mail_batch::pack_mail_batch(
            result,
            None,
            after,
            crate::mail_batch::MAIL_BATCH_MAX_UTF8_BYTES,
        )
    }
    fn post(
        &self,
        caller: &AuthenticatedPrincipal,
        input: &BoardPostInput,
        admission: &dyn AttachmentAdmission,
    ) -> BoardResult<PostOutcome>;
    fn add_child(
        &self,
        board: &BoardId,
        child: &ThreadId,
        partition: BoardTrustPartition,
    ) -> BoardResult<BoardMembership>;
    fn join(
        &self,
        caller: &AuthenticatedPrincipal,
        input: &BoardJoinInput,
    ) -> BoardResult<BoardJoinResult>;
    fn leave(
        &self,
        caller: &AuthenticatedPrincipal,
        input: &BoardLeaveInput,
    ) -> BoardResult<BoardLeaveResult>;
    fn channel(
        &self,
        caller: &AuthenticatedPrincipal,
        input: &BoardChannelInput,
    ) -> BoardResult<BoardChannelResult>;
    fn members(
        &self,
        caller: &AuthenticatedPrincipal,
        input: &BoardMembersInput,
    ) -> BoardResult<BoardMembersResult>;
    fn wait(
        &self,
        caller: &AuthenticatedPrincipal,
        input: &BoardWaitInput,
    ) -> BoardResult<BoardWaitResult>;
    fn expire_waiters(&self, board: &BoardId) -> BoardResult<Vec<BoardWaiterView>>;
    fn cancel_sync_wait(&self, caller_thread: &ThreadId);
    fn mark_accepted(
        &self,
        board: &BoardId,
        event_id: &BoardEventId,
        member_id: &BoardMemberId,
    ) -> BoardResult<BoardDeliveryReceipt>;
    fn ack(
        &self,
        caller: &AuthenticatedPrincipal,
        input: &BoardAckInput,
    ) -> BoardResult<BoardAckResult>;
    fn plan_read(
        &self,
        caller: &AuthenticatedPrincipal,
        input: &BoardPlanReadInput,
    ) -> BoardResult<BoardPlanReadResult>;
    fn plan_update(
        &self,
        caller: &AuthenticatedPrincipal,
        input: &BoardPlanUpdateInput,
    ) -> BoardResult<BoardPlanUpdateResult>;
    fn tombstone(
        &self,
        board: &BoardId,
        by: &AuthenticatedPrincipal,
    ) -> BoardResult<TombstoneOutcome>;
    fn compact(&self, board: &BoardId, retain_last: u64) -> BoardResult<u64>;
    /// Deliveries not yet handed to their recipient, for the host to (re)send after a restart.
    fn pending_deliveries(&self, board: &BoardId) -> BoardResult<Vec<DeliveryIntent>>;
    /// Parked waiters whose wake the host has not confirmed although a matching event exists.
    fn pending_wakes(&self, board: &BoardId) -> BoardResult<Vec<(BoardWaiterView, ThreadId)>>;
    /// End a parked waiter once its wake was delivered (or it is no longer wanted).
    fn close_waiter(
        &self,
        board: &BoardId,
        waiter_id: &BoardWaiterId,
        reason: &str,
    ) -> BoardResult<Option<BoardWaiterView>>;
    /// Whether the caller may see this board (the person, the host, or an active member thread).
    fn authorize(&self, caller: &AuthenticatedPrincipal, board: &BoardId) -> BoardResult<()>;
    fn stats(&self) -> StoreStats;
}
