//! When the host opens, watches and closes boards: at its start, as the stall monitor loses interest
//! in one, and around the deletion and restore of the thread that owns one. A board that stays open
//! keeps its thread's folder from being deleted on Windows (#7234).

use goat2_board::store::{BoardStore, ClosedBoard};
use goat2_board::{BoardWake, StallDecision, StallSnapshot};
use goat2_contracts::{BoardErrorCode, BoardId, BoardSummary, ThreadId};

use super::{BoardEffects, BoardServiceResult, HostBoardRuntime};

fn now_ms() -> u64 {
    crate::thread_rules::now_ms().max(0) as u64
}

/// Whether the stall monitor has anything to watch on the board.
fn has_posts(summary: &BoardSummary) -> bool {
    !summary.tombstoned && summary.high_water > 0
}

impl HostBoardRuntime {
    /// The host starts: watches every board with posts, sets the timers of parked waits, and
    /// returns the wakes the boards still owe. It opens every board, so [Self::close_idle_boards]
    /// follows once those wakes are handed over.
    pub async fn recover(&self) -> BoardServiceResult<Vec<BoardWake>> {
        let (owed, deadlines, active) = self
            .with_store(|store| {
                let mut active = Vec::new();
                for owner in store.board_owners()? {
                    let board = BoardId::for_owner(&owner);
                    if let Ok(Some(summary)) = store.summary(&board)
                        && has_posts(&summary)
                    {
                        active.push((board, summary.high_water));
                    }
                }
                Ok((store.all_owed_wakes()?, store.wait_deadlines()?, active))
            })
            .await?;
        let now = now_ms();
        for (board, high_water) in active {
            self.note_board_post(&board, high_water, now);
        }
        for (board, at) in deadlines {
            self.effects().waiter_parked(&board, at);
        }
        Ok(owed)
    }

    /// Closes the files of every open board that the stall monitor does not watch and nobody waits
    /// on. Each opens again on its next use.
    pub async fn close_idle_boards(&self) {
        let watched = self.active_stall_boards();
        let closed = self.with_store(move |store| {
            for board in store.open_boards() {
                if !watched.contains(&board) {
                    store.close_idle(&board)?;
                }
            }
            Ok(())
        });
        if let Err(e) = closed.await {
            tracing::warn!(%e, "idle boards stay open");
        }
    }

    /// What the stall monitor looks at, or None when the board cannot be read now. A board that is
    /// gone is not watched any more: a post that raced its thread's deletion can bring it back here.
    pub async fn watched_snapshot(&self, board: &BoardId) -> Option<StallSnapshot> {
        let id = board.clone();
        match self
            .with_store(move |store| store.stall_snapshot(&id))
            .await
        {
            Ok((_, snapshot)) => Some(snapshot),
            Err(e) => {
                if e.code() == BoardErrorCode::NotFound {
                    self.note_board_tombstoned(board);
                }
                None
            }
        }
    }

    /// [Self::evaluate_stall] for the monitor: the wake to hand over, if any. A board it stops
    /// watching is closed until its next use.
    pub async fn stall_wake(&self, snapshot: &StallSnapshot, now_ms: u64) -> Option<BoardWake> {
        match self.evaluate_stall(snapshot, now_ms) {
            StallDecision::EmitWake { wake, .. } => return Some(*wake),
            StallDecision::Dormant { .. } | StallDecision::Capped { .. } => {
                let board = snapshot.board_id.clone();
                let closed = self.with_store(move |store| store.close_idle(&board));
                if let Err(e) = closed.await {
                    tracing::warn!(%e, "a dormant board stays open");
                }
            }
            StallDecision::Healthy(_) | StallDecision::Pending { .. } => {}
        }
        None
    }

    /// Closes `owner`'s board so that the thread's folder can be deleted, for as long as the result
    /// lives. Waits for the calls using the board, so not on an async worker.
    pub fn close_for_delete(&self, owner: &ThreadId) -> std::io::Result<ClosedBoard> {
        (self.store().close_for_delete(owner))
            .map_err(|e| std::io::Error::other(format!("its board is still in use ({e})")))
    }

    /// `owner`'s thread is deleted and `closed` was its board: the stall monitor forgets it, and
    /// the wakes for the threads that waited on it are the caller's to hand over.
    pub fn thread_deleted(&self, owner: &ThreadId, closed: ClosedBoard) -> Vec<BoardWake> {
        self.note_board_tombstoned(&BoardId::for_owner(owner));
        closed.deleted()
    }

    /// `owner`'s thread was restored and its board with it: watches the board for stalls, and checks
    /// what it owes and when its waits end, as a start does.
    pub fn thread_restored(&self, owner: &ThreadId) {
        let board = BoardId::for_owner(owner);
        if let Ok(Some(summary)) = self.store().summary(&board)
            && has_posts(&summary)
        {
            self.note_board_post(&board, summary.high_water, now_ms());
        }
        self.effects().schedule_check(&board, 0, true);
    }
}
