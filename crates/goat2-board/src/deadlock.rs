//! Wait-for graph across every board of one store. A synchronous wait adds edges from the waiting
//! thread to the threads it waits on; an edge that would close a cycle (two or more threads) is refused
//! with the request already waiting the other way, and a thread blocked on one board cannot block on
//! another. Edges are rebuilt from parked answer waits when a board reopens.

use crate::{BoardError, BoardResult};
use goat2_contracts::{BoardEventId, BoardId, ThreadId};
use std::collections::{HashSet, VecDeque};
#[derive(Default)]
pub struct WaitGraph {
    edges: Vec<WaitEdge>,
}
pub struct WaitEdge {
    pub waiter: ThreadId,
    pub target: ThreadId,
    pub request_id: BoardEventId,
    pub board_id: BoardId,
}
impl WaitGraph {
    pub fn try_add(
        &mut self,
        waiter: &ThreadId,
        targets: &[ThreadId],
        request_id: &BoardEventId,
        board_id: &BoardId,
    ) -> BoardResult<()> {
        if self
            .edges
            .iter()
            .any(|e| &e.waiter == waiter && &e.board_id != board_id)
        {
            return Err(BoardError::NestedWait);
        }
        for target in targets {
            if target == waiter {
                return Err(BoardError::InvalidInput("self wait".into()));
            }
            let mut seen = HashSet::new();
            let mut queue = VecDeque::new();
            for edge in self.edges.iter().filter(|e| &e.waiter == target) {
                queue.push_back((&edge.target, &edge.request_id));
            }
            while let Some((node, first)) = queue.pop_front() {
                if node == waiter {
                    return Err(BoardError::CrossedDeadlock {
                        existing_request_id: first.clone(),
                    });
                }
                if seen.insert(node) {
                    for edge in self.edges.iter().filter(|e| &e.waiter == node) {
                        queue.push_back((&edge.target, first));
                    }
                }
            }
        }
        self.restore(waiter, targets, request_id, board_id);
        Ok(())
    }

    /// Recovery replays previously admitted waits. Even a legacy cycle must not
    /// prevent the board from opening to process its answers and deadlines.
    pub(crate) fn restore(
        &mut self,
        waiter: &ThreadId,
        targets: &[ThreadId],
        request_id: &BoardEventId,
        board_id: &BoardId,
    ) {
        self.edges.extend(targets.iter().map(|target| WaitEdge {
            waiter: waiter.clone(),
            target: target.clone(),
            request_id: request_id.clone(),
            board_id: board_id.clone(),
        }));
    }

    pub(crate) fn remove_on_board(&mut self, waiter: &ThreadId, board: &BoardId) {
        self.edges
            .retain(|e| &e.waiter != waiter || &e.board_id != board);
    }

    pub fn remove_request(&mut self, id: &BoardEventId) -> usize {
        let old = self.edges.len();
        self.edges.retain(|e| &e.request_id != id);
        old - self.edges.len()
    }
    pub fn remove_waiter(&mut self, id: &ThreadId) -> usize {
        let old = self.edges.len();
        self.edges.retain(|e| &e.waiter != id);
        old - self.edges.len()
    }
    pub fn remove_board(&mut self, id: &BoardId) -> usize {
        let old = self.edges.len();
        self.edges.retain(|e| &e.board_id != id);
        old - self.edges.len()
    }
    pub fn edge_count(&self) -> usize {
        self.edges.len()
    }
}
