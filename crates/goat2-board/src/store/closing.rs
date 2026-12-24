//! Closing boards the store has open: for good before their thread's folder is deleted, and to free
//! the files of boards nobody uses. Windows cannot rename or remove a folder while a file in it is
//! open, so a board that stays open keeps its thread from being deleted (#7234).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

use goat2_contracts::{BoardId, ThreadId};

use crate::error::{BoardError, BoardResult};
use crate::state::BoardState;
use crate::wake::BoardWake;

use super::file::{FileBoardStore, Shared, poisoned};

/// How long [FileBoardStore::close_for_delete] waits for the calls that are using the board. Each
/// is a short disk operation, so this only ends a wait that would never end.
const CLOSE_WAIT: Duration = Duration::from_secs(10);

/// The boards the store has open and those it must not open now, under one lock.
#[derive(Default)]
pub(super) struct Boards {
    pub(super) open: HashMap<BoardId, Shared>,
    /// Boards whose thread is being deleted.
    closed: HashMap<BoardId, Closed>,
    /// Boards whose thread was deleted since the store opened: none is made again without its thread.
    deleted: HashSet<BoardId>,
}

/// Why a board is not opened: its thread is being deleted.
#[derive(Default)]
struct Closed {
    /// The [ClosedBoard]s that hold it.
    holders: usize,
    /// What the other threads parked on it are told if the delete succeeds.
    parked: Vec<BoardWake>,
}

impl Boards {
    /// [BoardError::Busy] while the board's thread is being deleted.
    pub(super) fn refuse_closed(&self, board: &BoardId) -> BoardResult<()> {
        match self.closed.contains_key(board) {
            true => Err(BoardError::Busy),
            false => Ok(()),
        }
    }

    pub(super) fn was_deleted(&self, board: &BoardId) -> bool {
        self.deleted.contains(board)
    }
}

/// A board closed for the deletion of its thread ([FileBoardStore::close_for_delete]). While this
/// lives every call on the board answers [BoardError::Busy] and none of its files is open. After it
/// the board opens again on its next use, or does not exist when its folder is gone.
pub struct ClosedBoard {
    store: Arc<FileBoardStore>,
    board: BoardId,
}

impl ClosedBoard {
    /// The thread is deleted: the wakes for the other threads that were waiting on its board, which
    /// can never answer them.
    pub fn deleted(self) -> Vec<BoardWake> {
        let mut boards = (self.store.boards.lock()).unwrap_or_else(PoisonError::into_inner);
        boards.deleted.insert(self.board.clone());
        (boards.closed.get_mut(&self.board))
            .map(|closed| std::mem::take(&mut closed.parked))
            .unwrap_or_default()
    }
}

impl Drop for ClosedBoard {
    fn drop(&mut self) {
        let mut boards = (self.store.boards.lock()).unwrap_or_else(PoisonError::into_inner);
        if let Some(closed) = boards.closed.get_mut(&self.board) {
            closed.holders -= 1;
            if closed.holders == 0 {
                boards.closed.remove(&self.board);
            }
        }
    }
}

impl FileBoardStore {
    /// Closes `owner`'s board so its thread's folder can be deleted: waits for the calls using it,
    /// writes its snapshot and closes its files. May be held more than once (a delete that copies
    /// the folder first holds it across the copy). [BoardError::Busy] when a call does not end in
    /// time; the board then stays open. A thread without a board is held too, so none is made
    /// meanwhile.
    pub fn close_for_delete(self: &Arc<Self>, owner: &ThreadId) -> BoardResult<ClosedBoard> {
        let board = BoardId::for_owner(owner);
        let open = {
            let mut boards = self.boards.lock().map_err(poisoned)?;
            boards.closed.entry(board.clone()).or_default().holders += 1;
            boards.open.remove(&board)
        };
        let closed = ClosedBoard {
            store: Arc::clone(self),
            board,
        };
        if let Some(handle) = open {
            let parked = self.close(&closed.board, handle)?;
            let mut boards = self.boards.lock().map_err(poisoned)?;
            if let Some(entry) = boards.closed.get_mut(&closed.board) {
                entry.parked = parked;
            }
        }
        Ok(closed)
    }

    /// Closes a board taken out of the open ones, once this is the only reference to it.
    fn close(&self, board: &BoardId, mut handle: Shared) -> BoardResult<Vec<BoardWake>> {
        let deadline = Instant::now() + CLOSE_WAIT;
        let handle = loop {
            match Arc::try_unwrap(handle) {
                // Closed also after a call panicked on it: its files must not stay open.
                Ok(handle) => break handle.into_inner().unwrap_or_else(PoisonError::into_inner),
                Err(used) if Instant::now() < deadline => {
                    handle = used;
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(used) => {
                    let mut boards = self.boards.lock().map_err(poisoned)?;
                    boards.open.insert(board.clone(), used);
                    return Err(BoardError::Busy);
                }
            }
        };
        let parked = parked_elsewhere(board, &handle.state);
        self.graph()?.remove_board(board);
        // Dropping it writes the snapshot when one is due, then closes the journal and the lock.
        drop(handle);
        Ok(parked)
    }

    /// Closes a board that no call is using and nobody waits on; true when it is not open after
    /// this. It opens again on its next use. A board whose snapshot cannot be written stays open:
    /// the snapshot holds what the journal does not (how far each member read).
    pub fn close_idle(&self, board: &BoardId) -> BoardResult<bool> {
        let mut boards = self.boards.lock().map_err(poisoned)?;
        let Some(handle) = boards.open.get(board) else {
            return Ok(true);
        };
        // Under the lock of the open boards nobody can get another reference to it.
        if Arc::strong_count(handle) > 1 {
            return Ok(false);
        }
        {
            let mut handle = handle.lock().map_err(poisoned)?;
            if !handle.state.waiters.is_empty() || !handle.settle_snapshot() {
                return Ok(false);
            }
        }
        boards.open.remove(board);
        Ok(true)
    }

    /// The boards whose files are open now.
    pub fn open_boards(&self) -> Vec<BoardId> {
        let boards = self.boards.lock().unwrap_or_else(PoisonError::into_inner);
        boards.open.keys().cloned().collect()
    }

    /// Whether the board's thread is being deleted, or was since the store opened.
    pub fn is_going(&self, board: &BoardId) -> bool {
        let boards = self.boards.lock().unwrap_or_else(PoisonError::into_inner);
        boards.closed.contains_key(board) || boards.was_deleted(board)
    }
}

/// The wakes that tell every thread parked on `board`, except its owner, that the board is gone.
fn parked_elsewhere(board: &BoardId, state: &BoardState) -> Vec<BoardWake> {
    let owner = board.owner_thread_id();
    let mut waiters: Vec<_> = state.waiters.values().collect();
    waiters.sort_by(|a, b| a.waiter_id.cmp(&b.waiter_id));
    (waiters.into_iter())
        .filter_map(|waiter| {
            let member = state.members.get(&waiter.member_id)?;
            (member.active && Some(&member.thread_key) != owner.as_ref())
                .then(|| BoardWake::board_deleted(board, waiter, &member.thread_key))
        })
        .collect()
}
