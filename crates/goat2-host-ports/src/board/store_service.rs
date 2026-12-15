//! [BoardService] served from a [BoardStore]. Store calls touch the disk (append + fsync), so each runs
//! on the blocking pool, never on an async worker.

use std::sync::Arc;

use async_trait::async_trait;
use goat2_board::store::BoardStore;
use goat2_board::validate::AttachmentAdmission;
use goat2_contracts::{
    BoardAckInput, BoardAckResult, BoardErrorCode, BoardId, BoardJoinInput, BoardJoinResult,
    BoardLeaveInput, BoardLeaveResult, BoardMembersInput, BoardMembersResult, BoardPlanReadInput,
    BoardPlanReadResult, BoardPlanUpdateInput, BoardPlanUpdateResult, BoardPostInput,
    BoardPostResult, BoardReadInput, BoardReadResult, BoardSummary, BoardWaitInput,
    BoardWaitResult,
};

use super::{BoardCaller, BoardService, BoardServiceError, BoardServiceResult};

/// Serves [BoardService] from a store and the host's attachment admission.
pub struct StoreBoardService<S: BoardStore + 'static> {
    store: Arc<S>,
    admission: Arc<dyn AttachmentAdmission>,
}

impl<S: BoardStore + 'static> StoreBoardService<S> {
    pub fn new(store: Arc<S>, admission: Arc<dyn AttachmentAdmission>) -> Self {
        Self { store, admission }
    }

    pub fn store(&self) -> &Arc<S> {
        &self.store
    }

    async fn run<T, F>(&self, op: F) -> BoardServiceResult<T>
    where
        T: Send + 'static,
        F: FnOnce(&S) -> goat2_board::BoardResult<T> + Send + 'static,
    {
        let store = Arc::clone(&self.store);
        tokio::task::spawn_blocking(move || op(&store))
            .await
            .map_err(|error| BoardServiceError::new(BoardErrorCode::Io, error.to_string()))?
            .map_err(BoardServiceError::from)
    }
}

#[async_trait]
impl<S: BoardStore + 'static> BoardService for StoreBoardService<S> {
    async fn summary(
        &self,
        _caller: &BoardCaller,
        board_id: &BoardId,
    ) -> BoardServiceResult<Option<BoardSummary>> {
        let board_id = board_id.clone();
        self.run(move |store| store.summary(&board_id)).await
    }

    async fn read(
        &self,
        caller: &BoardCaller,
        input: BoardReadInput,
    ) -> BoardServiceResult<BoardReadResult> {
        let caller = caller.clone();
        self.run(move |store| store.read(&caller, &input)).await
    }

    async fn post(
        &self,
        caller: &BoardCaller,
        input: BoardPostInput,
    ) -> BoardServiceResult<BoardPostResult> {
        let caller = caller.clone();
        let admission = Arc::clone(&self.admission);
        self.run(move |store| {
            store
                .post(&caller, &input, admission.as_ref())
                .map(|outcome| outcome.result)
        })
        .await
    }

    async fn wait(
        &self,
        caller: &BoardCaller,
        input: BoardWaitInput,
    ) -> BoardServiceResult<BoardWaitResult> {
        let caller = caller.clone();
        self.run(move |store| store.wait(&caller, &input)).await
    }

    async fn ack(
        &self,
        caller: &BoardCaller,
        input: BoardAckInput,
    ) -> BoardServiceResult<BoardAckResult> {
        let caller = caller.clone();
        self.run(move |store| store.ack(&caller, &input)).await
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
        let board_id = board_id.clone();
        self.run(move |store| store.tombstone(&board_id, &caller).map(|_| ()))
            .await
    }
}
