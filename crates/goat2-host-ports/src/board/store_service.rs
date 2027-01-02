//! [BoardService] served from a [BoardStore]. Store calls touch the disk (append + fsync), so each runs
//! on the blocking pool, never on an async worker. What a committed post or tombstone must cause outside
//! the store (mailbox deliveries, waking parked waiters and the owner) goes to the host's [BoardEffects];
//! the same work stays listed by [BoardStore::pending_deliveries] and [BoardStore::pending_wakes] until the
//! host confirms it ([BoardStore::mark_accepted], [BoardStore::close_waiter]), so nothing is lost when a
//! hand-off fails or the host restarts.

use std::sync::Arc;

use async_trait::async_trait;
use goat2_board::store::{BoardStore, PostOutcome, TombstoneOutcome};
use goat2_contracts::{
    BoardAckInput, BoardAckResult, BoardChannelInput, BoardChannelResult, BoardDeliveryReceipt,
    BoardErrorCode, BoardId, BoardJoinInput, BoardJoinResult, BoardLeaveInput, BoardLeaveResult,
    BoardMembersInput, BoardMembersResult, BoardPlanReadInput, BoardPlanReadResult,
    BoardPlanUpdateInput, BoardPlanUpdateResult, BoardPostInput, BoardPostResult, BoardReadInput,
    BoardReadResult, BoardSummary, BoardWaitInput, BoardWaitResult,
};

use super::{BoardAttachments, BoardCaller, BoardService, BoardServiceError, BoardServiceResult};

/// The host side of committed board changes. Called after the change is durable; a failed hand-off is
/// recovered from the store's pending lists, so implementations need not retry inline.
pub trait BoardEffects: Send + Sync + 'static {
    fn channels_changed(&self, _board_id: &BoardId) {}
    /// An acknowledgement committed (a member's read or resolved receipt, or the person's resolve):
    /// live views push it as a `receipt` update. Best effort; a reload reads it back
    /// (`BoardReadResult::resolved_receipts`).
    fn receipt_committed(&self, _board_id: &BoardId, _receipt: &BoardDeliveryReceipt) {}
    /// A new (not replayed) post committed: hand `outcome.deliveries` to the recipients' mailboxes, wake
    /// `outcome.woken` threads and, when `outcome.wake_owner`, the owner.
    fn post_committed(&self, board_id: &BoardId, outcome: &PostOutcome);
    /// Re-arm the host timer after the journal commit, including when the RPC is cancelled.
    fn waiter_parked(&self, _board_id: &BoardId, _expires_at_ms: u64) {}
    /// The board was tombstoned: drop queued deliveries and cancelled waiters for it.
    fn tombstoned(&self, board_id: &BoardId, outcome: &TombstoneOutcome);
}

/// Serves [BoardService] from a store, the host's attachment admission and its effects.
pub struct StoreBoardService<S: BoardStore + 'static> {
    store: Arc<S>,
    attachments: Arc<dyn BoardAttachments>,
    effects: Arc<dyn BoardEffects>,
}

impl<S: BoardStore + 'static> StoreBoardService<S> {
    pub fn new(
        store: Arc<S>,
        attachments: Arc<dyn BoardAttachments>,
        effects: Arc<dyn BoardEffects>,
    ) -> Self {
        Self {
            store,
            attachments,
            effects,
        }
    }

    pub fn store(&self) -> &Arc<S> {
        &self.store
    }

    /// Runs a store operation on the blocking pool.
    pub(super) async fn run<T, F>(&self, op: F) -> BoardServiceResult<T>
    where
        T: Send + 'static,
        F: FnOnce(&S) -> goat2_board::BoardResult<T> + Send + 'static,
    {
        let store = Arc::clone(&self.store);
        blocking(move || op(&store)).await
    }
}

/// Runs `op` on the blocking pool, with errors as the wire reports them.
async fn blocking<T: Send + 'static>(
    op: impl FnOnce() -> goat2_board::BoardResult<T> + Send + 'static,
) -> BoardServiceResult<T> {
    tokio::task::spawn_blocking(op)
        .await
        .map_err(|error| BoardServiceError::new(BoardErrorCode::Io, error.to_string()))?
        .map_err(BoardServiceError::from)
}

#[async_trait]
impl<S: BoardStore + 'static> BoardService for StoreBoardService<S> {
    async fn summary(
        &self,
        caller: &BoardCaller,
        board_id: &BoardId,
    ) -> BoardServiceResult<Option<BoardSummary>> {
        let caller = caller.clone();
        let board_id = board_id.clone();
        self.run(move |store| {
            let Some(summary) = store.summary(&board_id)? else {
                return Ok(None);
            };
            store.authorize(&caller, &board_id)?;
            Ok(Some(summary))
        })
        .await
    }

    async fn read(
        &self,
        caller: &BoardCaller,
        input: BoardReadInput,
    ) -> BoardServiceResult<BoardReadResult> {
        let caller = caller.clone();
        self.run(move |store| store.read(&caller, &input)).await
    }

    async fn read_mail_batch(
        &self,
        caller: &BoardCaller,
        input: BoardReadInput,
    ) -> BoardServiceResult<goat2_board::BoardMailBatchResult> {
        let caller = caller.clone();
        self.run(move |store| store.read_mail_batch(&caller, &input))
            .await
    }

    async fn post(
        &self,
        caller: &BoardCaller,
        input: BoardPostInput,
    ) -> BoardServiceResult<BoardPostResult> {
        let caller = caller.clone();
        // Handles are checked against the board owner's files only.
        let admission = self.attachments.for_board(&input.board_id);
        let board_id = input.board_id.clone();
        // The named uploads are kept from the upload sweep before the post can be written.
        let hold = {
            let attachments = Arc::clone(&self.attachments);
            let (board, ids) = (board_id.clone(), input.attachment_ids.clone());
            let key = format!(
                "board:{}:{}:{}",
                board_id.as_str(),
                caller.idempotency_key(),
                input.client_request_id
            );
            blocking(move || attachments.hold_for_post(&board, &ids, &key)).await?
        };
        let posted = self
            .run(move |store| store.post(&caller, &input, admission.as_ref()))
            .await;
        let outcome = match posted {
            Ok(outcome) => outcome,
            Err(error) => {
                // A refusal wrote nothing: give the hold back. An I/O failure may have written the
                // event, so its uploads stay kept.
                if let Some(hold) = hold.filter(|_| error.code() != BoardErrorCode::Io) {
                    let attachments = Arc::clone(&self.attachments);
                    if let Err(join) =
                        tokio::task::spawn_blocking(move || attachments.release(hold)).await
                    {
                        tracing::warn!(%join, "board post refused; its uploads stay kept");
                    }
                }
                return Err(error);
            }
        };
        if !outcome.result.replayed {
            self.effects.post_committed(&board_id, &outcome);
        }
        Ok(outcome.result)
    }

    async fn wait(
        &self,
        caller: &BoardCaller,
        input: BoardWaitInput,
    ) -> BoardServiceResult<BoardWaitResult> {
        let caller = caller.clone();
        let effects = self.effects.clone();
        self.run(move |store| {
            let result = store.wait(&caller, &input)?;
            if let BoardWaitResult::Parked { waiter } = &result {
                effects.waiter_parked(&input.board_id, waiter.expires_at_ms);
            }
            Ok(result)
        })
        .await
    }

    async fn ack(
        &self,
        caller: &BoardCaller,
        input: BoardAckInput,
    ) -> BoardServiceResult<BoardAckResult> {
        let caller = caller.clone();
        let effects = self.effects.clone();
        self.run(move |store| {
            let result = store.ack(&caller, &input)?;
            effects.receipt_committed(&input.board_id, &result.receipt);
            Ok(result)
        })
        .await
    }

    async fn channel(
        &self,
        caller: &BoardCaller,
        input: BoardChannelInput,
    ) -> BoardServiceResult<BoardChannelResult> {
        let caller = caller.clone();
        let effects = self.effects.clone();
        self.run(move |store| {
            let result = store.channel(&caller, &input)?;
            if input.op != goat2_contracts::BoardChannelOp::List {
                effects.channels_changed(&input.board_id);
            }
            Ok(result)
        })
        .await
    }

    async fn members(
        &self,
        caller: &BoardCaller,
        input: BoardMembersInput,
    ) -> BoardServiceResult<BoardMembersResult> {
        let caller = caller.clone();
        self.run(move |store| store.members(&caller, &input)).await
    }

    async fn join(
        &self,
        caller: &BoardCaller,
        input: BoardJoinInput,
    ) -> BoardServiceResult<BoardJoinResult> {
        let caller = caller.clone();
        self.run(move |store| store.join(&caller, &input)).await
    }

    async fn leave(
        &self,
        caller: &BoardCaller,
        input: BoardLeaveInput,
    ) -> BoardServiceResult<BoardLeaveResult> {
        let caller = caller.clone();
        self.run(move |store| store.leave(&caller, &input)).await
    }

    async fn plan_read(
        &self,
        caller: &BoardCaller,
        input: BoardPlanReadInput,
    ) -> BoardServiceResult<BoardPlanReadResult> {
        let caller = caller.clone();
        self.run(move |store| store.plan_read(&caller, &input))
            .await
    }

    async fn plan_update(
        &self,
        caller: &BoardCaller,
        input: BoardPlanUpdateInput,
    ) -> BoardServiceResult<BoardPlanUpdateResult> {
        let caller = caller.clone();
        self.run(move |store| store.plan_update(&caller, &input))
            .await
    }

    async fn tombstone(&self, caller: &BoardCaller, board_id: &BoardId) -> BoardServiceResult<()> {
        let caller = caller.clone();
        let target = board_id.clone();
        let outcome = self
            .run(move |store| store.tombstone(&target, &caller))
            .await?;
        self.effects.tombstoned(board_id, &outcome);
        Ok(())
    }
}
