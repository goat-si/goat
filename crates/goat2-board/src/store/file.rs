//! [FileBoardStore]: boards under `<threads root>/<owner-thread-id>/board/`, opened lazily.
//!
//! Opening the store touches nothing on disk; a board folder exists only after [BoardStore::create_board].
//! Each board has its own mutex (every operation on a board is serialized) and an exclusive lock file, so a
//! second store on the same folder gets [BoardError::Busy]. The wait-for graph spans every board of the
//! store; the lock order is always board, then graph.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use goat2_contracts::{
    BoardAckInput, BoardAckResult, BoardDeliveryReceipt, BoardEventId, BoardId, BoardJoinInput,
    BoardJoinResult, BoardLeaveInput, BoardLeaveResult, BoardMemberId, BoardMembersInput,
    BoardMembersResult, BoardMembership, BoardMembershipOrigin, BoardPlanReadInput,
    BoardPlanReadResult, BoardPlanUpdateInput, BoardPlanUpdateResult, BoardPostInput,
    BoardReadInput, BoardReadResult, BoardSummary, BoardTrustPartition, BoardWaitInput,
    BoardWaitResult, BoardWaiterView, ThreadId,
};

use crate::clock::Clock;
use crate::deadlock::WaitGraph;
use crate::error::{BoardError, BoardResult};
use crate::principal::AuthenticatedPrincipal;
use crate::validate::AttachmentAdmission;
use crate::wake::BoardEffectiveWakePolicy;

use super::handle::BoardHandle;
use super::layout::BoardLayout;
use super::{BoardStore, PostOutcome, StatsCounters, StoreStats, TombstoneOutcome};

type Shared = Arc<Mutex<BoardHandle>>;

/// The file-backed board store.
pub struct FileBoardStore {
    root: PathBuf,
    clock: Arc<dyn Clock>,
    boards: Mutex<HashMap<BoardId, Shared>>,
    graph: Mutex<WaitGraph>,
    stats: StatsCounters,
}

fn poisoned<T>(_: T) -> BoardError {
    BoardError::Io("board lock poisoned".into())
}

impl FileBoardStore {
    /// A store over `threads_root`. Creates nothing.
    pub fn open(threads_root: PathBuf, clock: Arc<dyn Clock>) -> BoardResult<Self> {
        Ok(Self {
            root: threads_root,
            clock,
            boards: Mutex::new(HashMap::new()),
            graph: Mutex::new(WaitGraph::default()),
            stats: StatsCounters::default(),
        })
    }

    fn now(&self) -> (u64, String) {
        let now = self.clock.now_ms();
        (now, self.clock.rfc3339(now))
    }

    /// The open handle of a board, loading it on first use. None when the board was never created.
    fn handle(&self, board: &BoardId) -> BoardResult<Option<Shared>> {
        let mut boards = self.boards.lock().map_err(poisoned)?;
        if let Some(handle) = boards.get(board) {
            return Ok(Some(Arc::clone(handle)));
        }
        let layout = BoardLayout::for_board(&self.root, board)?;
        if !layout.journal.is_file() {
            return Ok(None);
        }
        let owner = board
            .owner_thread_id()
            .ok_or_else(|| BoardError::InvalidInput("invalid board id".into()))?;
        let handle = Arc::new(Mutex::new(BoardHandle::open(layout, &owner, &self.stats)?));
        boards.insert(board.clone(), Arc::clone(&handle));
        Ok(Some(handle))
    }

    fn with_board<T>(
        &self,
        board: &BoardId,
        op: impl FnOnce(&mut BoardHandle) -> BoardResult<T>,
    ) -> BoardResult<T> {
        let handle = self.handle(board)?.ok_or(BoardError::NotFound)?;
        let mut guard = handle.lock().map_err(poisoned)?;
        op(&mut guard)
    }

    fn graph(&self) -> BoardResult<MutexGuard<'_, WaitGraph>> {
        self.graph.lock().map_err(poisoned)
    }

    /// Live synchronous wait edges (tests and diagnostics).
    pub fn wait_edge_count(&self) -> usize {
        self.graph
            .lock()
            .map(|graph| graph.edge_count())
            .unwrap_or(0)
    }

    /// Write every open board's snapshot now (clean shutdown).
    pub fn flush(&self) -> BoardResult<()> {
        let handles: Vec<Shared> = self
            .boards
            .lock()
            .map_err(poisoned)?
            .values()
            .cloned()
            .collect();
        for handle in handles {
            handle.lock().map_err(poisoned)?.write_snapshot()?;
        }
        Ok(())
    }
}

impl BoardStore for FileBoardStore {
    fn create_board(
        &self,
        owner: &ThreadId,
        partition: BoardTrustPartition,
        wake: BoardEffectiveWakePolicy,
    ) -> BoardResult<BoardSummary> {
        let board = BoardId::for_owner(owner);
        let layout = BoardLayout::for_owner(&self.root, owner)?;
        let (now, at) = self.now();
        let mut boards = self.boards.lock().map_err(poisoned)?;
        let existing = match boards.get(&board) {
            Some(handle) => Some(Arc::clone(handle)),
            None if layout.journal.is_file() => {
                let handle = Arc::new(Mutex::new(BoardHandle::open(
                    layout.clone(),
                    owner,
                    &self.stats,
                )?));
                boards.insert(board.clone(), Arc::clone(&handle));
                Some(handle)
            }
            None => None,
        };
        if let Some(handle) = existing {
            let mut guard = handle.lock().map_err(poisoned)?;
            if guard.state.tombstoned {
                return Err(BoardError::Tombstoned);
            }
            if guard.owner_member.is_none() {
                // A crash between the header and the owner's join: finish the creation.
                let partition = guard.partition();
                guard.add_member(owner, BoardMembershipOrigin::Owner, partition, now, at)?;
            }
            return Ok(guard.summary());
        }
        let mut handle = BoardHandle::create(layout, owner, partition, wake)?;
        handle.add_member(owner, BoardMembershipOrigin::Owner, partition, now, at)?;
        // Both files are derived from the journal and rebuilt on open when these writes fail.
        let _ = handle.write_plan_file();
        let _ = handle.write_snapshot();
        let summary = handle.summary();
        boards.insert(board, Arc::new(Mutex::new(handle)));
        Ok(summary)
    }

    fn summary(&self, board: &BoardId) -> BoardResult<Option<BoardSummary>> {
        match self.handle(board)? {
            Some(handle) => Ok(Some(handle.lock().map_err(poisoned)?.summary())),
            None => Ok(None),
        }
    }

    fn read(
        &self,
        caller: &AuthenticatedPrincipal,
        input: &BoardReadInput,
    ) -> BoardResult<BoardReadResult> {
        self.with_board(&input.board_id, |board| {
            board.read(caller, input, &self.stats)
        })
    }

    fn post(
        &self,
        caller: &AuthenticatedPrincipal,
        input: &BoardPostInput,
        admission: &dyn AttachmentAdmission,
    ) -> BoardResult<PostOutcome> {
        let (now, at) = self.now();
        self.with_board(&input.board_id, |board| {
            let outcome = board.post(caller, input, admission, now, at, &self.stats)?;
            let sync_threads: Vec<&ThreadId> = outcome
                .woken
                .iter()
                .filter(|(waiter, _)| waiter.until_answer_to.is_some())
                .map(|(_, thread)| thread)
                .collect();
            if !sync_threads.is_empty() {
                let mut graph = self.graph()?;
                for thread in sync_threads {
                    graph.remove_waiter(thread);
                }
            }
            Ok(outcome)
        })
    }

    fn add_child(
        &self,
        board: &BoardId,
        child: &ThreadId,
        partition: BoardTrustPartition,
    ) -> BoardResult<BoardMembership> {
        let (now, at) = self.now();
        self.with_board(board, |board| {
            board.add_member(
                child,
                BoardMembershipOrigin::ImplicitChild,
                partition,
                now,
                at,
            )
        })
    }

    fn join(
        &self,
        caller: &AuthenticatedPrincipal,
        input: &BoardJoinInput,
    ) -> BoardResult<BoardJoinResult> {
        let (now, at) = self.now();
        self.with_board(&input.board_id, |board| board.join(caller, now, at))
    }

    fn leave(
        &self,
        caller: &AuthenticatedPrincipal,
        input: &BoardLeaveInput,
    ) -> BoardResult<BoardLeaveResult> {
        let (now, at) = self.now();
        self.with_board(&input.board_id, |board| {
            let thread = caller.thread_key().cloned();
            let (result, _) = board.leave(caller, now, at)?;
            if let Some(thread) = thread {
                self.graph()?.remove_waiter(&thread);
            }
            Ok(result)
        })
    }

    fn members(
        &self,
        caller: &AuthenticatedPrincipal,
        input: &BoardMembersInput,
    ) -> BoardResult<BoardMembersResult> {
        self.with_board(&input.board_id, |board| {
            board.members(caller, input, &self.stats)
        })
    }

    fn wait(
        &self,
        caller: &AuthenticatedPrincipal,
        input: &BoardWaitInput,
    ) -> BoardResult<BoardWaitResult> {
        let (now, _) = self.now();
        self.with_board(&input.board_id, |board| {
            board.wait(caller, input, &self.graph, now, &self.stats)
        })
    }

    fn expire_waiters(&self, board: &BoardId) -> BoardResult<Vec<BoardWaiterView>> {
        let (now, _) = self.now();
        self.with_board(board, |handle| {
            let expired = handle.expire_waiters(now)?;
            let mut graph = self.graph()?;
            for waiter in expired
                .iter()
                .filter(|waiter| waiter.until_answer_to.is_some())
            {
                if let Some(member) = handle.state.members.get(&waiter.member_id) {
                    graph.remove_waiter(&member.thread_key);
                }
            }
            Ok(expired)
        })
    }

    fn cancel_sync_wait(&self, caller_thread: &ThreadId) {
        let Ok(boards) = self.boards.lock() else {
            return;
        };
        let handles: Vec<Shared> = boards.values().cloned().collect();
        drop(boards);
        for handle in handles {
            let Ok(mut board) = handle.lock() else {
                continue;
            };
            let ids: Vec<_> = board
                .sync_waiters
                .iter()
                .filter(|(_, thread)| *thread == caller_thread)
                .map(|(id, _)| id.clone())
                .collect();
            for waiter_id in ids {
                let _ = board.commit(super::records::RecordBody::WaiterClosed {
                    waiter_id,
                    reason: "cancelled".into(),
                });
            }
            if let Ok(mut graph) = self.graph.lock() {
                graph.remove_waiter(caller_thread);
            }
        }
    }

    fn mark_accepted(
        &self,
        board: &BoardId,
        event_id: &BoardEventId,
        member_id: &BoardMemberId,
    ) -> BoardResult<BoardDeliveryReceipt> {
        let (_, at) = self.now();
        self.with_board(board, |board| board.mark_accepted(event_id, member_id, at))
    }

    fn ack(
        &self,
        caller: &AuthenticatedPrincipal,
        input: &BoardAckInput,
    ) -> BoardResult<BoardAckResult> {
        let (_, at) = self.now();
        self.with_board(&input.board_id, |board| board.ack(caller, input, at))
    }

    fn plan_read(
        &self,
        caller: &AuthenticatedPrincipal,
        input: &BoardPlanReadInput,
    ) -> BoardResult<BoardPlanReadResult> {
        self.with_board(&input.board_id, |board| board.plan_read(caller))
    }

    fn plan_update(
        &self,
        caller: &AuthenticatedPrincipal,
        input: &BoardPlanUpdateInput,
    ) -> BoardResult<BoardPlanUpdateResult> {
        let (_, at) = self.now();
        self.with_board(&input.board_id, |board| {
            board.plan_update(caller, input, at)
        })
    }

    fn tombstone(
        &self,
        board: &BoardId,
        by: &AuthenticatedPrincipal,
    ) -> BoardResult<TombstoneOutcome> {
        let (now, at) = self.now();
        self.with_board(board, |handle| {
            let outcome = handle.tombstone(by, now, at)?;
            self.graph()?.remove_board(board);
            Ok(outcome)
        })
    }

    fn compact(&self, board: &BoardId, retain_last: u64) -> BoardResult<u64> {
        let result = self.with_board(board, |handle| {
            if let Some(reason) = &handle.read_only {
                return Err(BoardError::ReadOnly(reason.clone()));
            }
            let high_water = handle.state.high_water;
            let target = high_water
                .saturating_sub(retain_last)
                .saturating_add(1)
                .max(handle.header.retained_from_seq);
            if target > handle.header.retained_from_seq {
                handle.compact(target, &self.stats)?;
            }
            Ok(handle.header.retained_from_seq)
        });
        if result.is_err() {
            // Drop the handle so the next use reopens the board and finishes or undoes the swap.
            if let Ok(mut boards) = self.boards.lock() {
                boards.remove(board);
            }
        }
        result
    }

    fn pending_deliveries(
        &self,
        board: &BoardId,
    ) -> BoardResult<Vec<crate::delivery::DeliveryIntent>> {
        self.with_board(board, |handle| Ok(handle.pending_deliveries()))
    }

    fn pending_wakes(&self, board: &BoardId) -> BoardResult<Vec<(BoardWaiterView, ThreadId)>> {
        self.with_board(board, |handle| handle.pending_wakes(&self.stats))
    }

    fn close_waiter(
        &self,
        board: &BoardId,
        waiter_id: &goat2_contracts::BoardWaiterId,
        reason: &str,
    ) -> BoardResult<Option<BoardWaiterView>> {
        self.with_board(board, |handle| {
            let sync_thread = handle.sync_waiters.get(waiter_id).cloned();
            let closed = handle.close_waiter(waiter_id, reason)?;
            if let Some(thread) = sync_thread {
                self.graph()?.remove_waiter(&thread);
            }
            Ok(closed)
        })
    }

    fn authorize(&self, caller: &AuthenticatedPrincipal, board: &BoardId) -> BoardResult<()> {
        self.with_board(board, |handle| handle.resolve(caller).map(|_| ()))
    }

    fn stats(&self) -> StoreStats {
        self.stats.snapshot()
    }
}
