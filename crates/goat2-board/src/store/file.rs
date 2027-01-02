//! [FileBoardStore]: boards under `<threads root>/<owner-thread-id>/board/`, opened lazily.
//!
//! Opening the store touches nothing on disk; a board folder exists only after [BoardStore::create_board].
//! Each board has its own mutex (every operation on a board is serialized) and an exclusive lock file, so a
//! second store on the same folder gets [BoardError::Busy]. The wait-for graph spans every board of the
//! store; the lock order is always board, then graph.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use goat2_contracts::{
    BoardAckInput, BoardAckResult, BoardChannelInput, BoardChannelResult, BoardDeliveryReceipt,
    BoardEventId, BoardId, BoardJoinInput, BoardJoinResult, BoardLeaveInput, BoardLeaveResult,
    BoardMemberId, BoardMembersInput, BoardMembersResult, BoardMembership, BoardMembershipOrigin,
    BoardPlanReadInput, BoardPlanReadResult, BoardPlanUpdateInput, BoardPlanUpdateResult,
    BoardPostInput, BoardPrincipal, BoardReadInput, BoardReadResult, BoardSummary,
    BoardTrustPartition, BoardWaitInput, BoardWaitResult, BoardWaiterView, ThreadId,
};

use crate::clock::Clock;
use crate::deadlock::WaitGraph;
use crate::error::{BoardError, BoardResult};
use crate::principal::AuthenticatedPrincipal;
use crate::validate::AttachmentAdmission;
use crate::wake::{BoardEffectiveWakePolicy, BoardWake, ChildResult, WakeConfirm};

use super::records::RecordBody;

use super::closing::Boards;
use super::handle::BoardHandle;
use super::layout::BoardLayout;
use super::{BoardStore, PostOutcome, StatsCounters, StoreStats, TombstoneOutcome};

pub(super) type Shared = Arc<Mutex<BoardHandle>>;

/// The file-backed board store.
pub struct FileBoardStore {
    root: PathBuf,
    clock: Arc<dyn Clock>,
    pub(super) boards: Mutex<Boards>,
    graph: Mutex<WaitGraph>,
    stats: StatsCounters,
}

pub(super) fn poisoned<T>(_: T) -> BoardError {
    BoardError::Io("board lock poisoned".into())
}

impl FileBoardStore {
    /// Trusted host metadata for an active membership.
    pub fn set_member_alias(
        &self,
        board: &BoardId,
        id: &BoardMemberId,
        alias: Option<String>,
    ) -> BoardResult<()> {
        self.with_board(board, |handle| {
            handle.set_alias(id, alias, self.clock.now_ms())
        })
    }

    pub fn set_member_host(
        &self,
        board: &BoardId,
        id: &BoardMemberId,
        host_name: Option<String>,
    ) -> BoardResult<()> {
        self.with_board(board, |handle| {
            handle.ensure_writable()?;
            let member = handle
                .state
                .members
                .get(id)
                .filter(|m| m.active)
                .ok_or(BoardError::NotMember)?;
            if member.host_name != host_name {
                handle.commit(RecordBody::Channel {
                    delta: super::records::ChannelDelta::SetHostName {
                        member_id: id.clone(),
                        host_name,
                    },
                })?;
            }
            Ok(())
        })
    }

    /// The seq of a retained or compacted event by id, from the board's event index (the host reads
    /// who posted a delivery's event without scanning the journal). None: no such event.
    pub fn event_seq(&self, board: &BoardId, event_id: &BoardEventId) -> BoardResult<Option<u64>> {
        self.with_board(board, |handle| {
            Ok(handle.state.events.get(event_id).map(|index| index.seq))
        })
    }

    /// The thread behind every member the board ever had, members who left included.
    pub fn member_threads(&self, board: &BoardId) -> BoardResult<Vec<(BoardMemberId, ThreadId)>> {
        self.with_board(board, |handle| Ok(handle.member_threads()))
    }

    /// Snapshot of board members, recent events, and plan outcomes for the 0-token stall monitor
    /// and `board status`.
    pub fn stall_snapshot(
        &self,
        board: &BoardId,
    ) -> BoardResult<(BoardSummary, crate::StallSnapshot)> {
        self.with_board(board, |handle| Ok(handle.stall_snapshot()))
    }

    /// Resolves an optional operator wake target (`None` -> owner, or `bmb_*`, `@alias`, `@owner`,
    /// or thread id) to `(member_id, thread_key, high_water)`.
    pub fn resolve_wake_target(
        &self,
        board: &BoardId,
        member_ref: Option<&str>,
    ) -> BoardResult<(BoardMemberId, ThreadId, u64)> {
        self.with_board(board, |handle| handle.resolve_wake_target(member_ref))
    }

    /// A store over `threads_root`. Creates nothing.
    pub fn open(threads_root: PathBuf, clock: Arc<dyn Clock>) -> BoardResult<Self> {
        Ok(Self {
            root: threads_root,
            clock,
            boards: Mutex::new(Boards::default()),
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
        boards.refuse_closed(board)?;
        if let Some(handle) = boards.open.get(board) {
            return Ok(Some(Arc::clone(handle)));
        }
        let layout = BoardLayout::for_board(&self.root, board)?;
        if !layout.journal.is_file() {
            return Ok(None);
        }
        let owner = board
            .owner_thread_id()
            .ok_or_else(|| BoardError::InvalidInput("invalid board id".into()))?;
        let handle = self.reopen(layout, &owner)?;
        boards.open.insert(board.clone(), Arc::clone(&handle));
        Ok(Some(handle))
    }

    fn reopen(&self, layout: BoardLayout, owner: &ThreadId) -> BoardResult<Shared> {
        let mut handle = BoardHandle::open(layout, owner, &self.stats)?;
        let mut graph = self.graph()?;
        if let Err(error) = handle.restore_wait_edges(&mut graph, self.clock.now_ms(), &self.stats)
        {
            graph.remove_board(&handle.board_id);
            return Err(error);
        }
        Ok(Arc::new(Mutex::new(handle)))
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

    pub(super) fn graph(&self) -> BoardResult<MutexGuard<'_, WaitGraph>> {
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
            .open
            .values()
            .cloned()
            .collect();
        for handle in handles {
            handle.lock().map_err(poisoned)?.write_snapshot()?;
        }
        Ok(())
    }

    /// The board's effective wake policy; None when the owner never created a board (nothing is
    /// created).
    pub fn wake_policy(&self, board: &BoardId) -> BoardResult<Option<BoardEffectiveWakePolicy>> {
        let Some(handle) = self.handle(board)? else {
            return Ok(None);
        };
        let policy = handle.lock().map_err(poisoned)?.wake_policy();
        Ok(Some(policy))
    }

    /// Changes the board's wake policy or, with `thread`, pins the policy that member thread's
    /// results follow (an explicit request to be woken by them pins [BoardEffectiveWakePolicy::Always]).
    pub fn set_wake_policy(
        &self,
        board: &BoardId,
        policy: BoardEffectiveWakePolicy,
        thread: Option<&ThreadId>,
    ) -> BoardResult<()> {
        self.with_board(board, |handle| {
            handle.ensure_writable()?;
            let thread_key = thread.cloned();
            handle
                .commit(RecordBody::WakePolicy { policy, thread_key })
                .map(|_| ())
        })
    }

    /// The post recording a child's result on its owner's board, with the child membership that
    /// writes it, when the result goes to the board instead of waking the owner: the board exists and
    /// is writable, the child is an active member and the policy that applies to it routes the status
    /// ([BoardEffectiveWakePolicy::routes_child_result]). None otherwise; nothing is created. The post
    /// is None when the board already holds it: within the idempotency window from its record, and
    /// with `recovering` (restart recovery) also from the journal, so a recovery never posts twice.
    pub fn child_result_route(
        &self,
        result: &ChildResult,
        recovering: bool,
    ) -> BoardResult<Option<(AuthenticatedPrincipal, Option<BoardPostInput>)>> {
        let (child, status) = (&result.child, &result.status);
        let board = BoardId::for_owner(&result.owner);
        let Some(handle) = self.handle(&board)? else {
            return Ok(None);
        };
        let handle = handle.lock().map_err(poisoned)?;
        let member = (handle.state.thread_members.get(child))
            .and_then(|id| handle.state.members.get(id))
            .filter(|member| member.active);
        let (Some(member), Ok(())) = (member, handle.ensure_writable()) else {
            return Ok(None);
        };
        let policy = match Self::pinned(&self.root, &result.owner, child)? {
            true => BoardEffectiveWakePolicy::Always,
            false => {
                (handle.thread_wake.get(child).copied()).unwrap_or_else(|| handle.wake_policy())
            }
        };
        if !policy.routes_child_result(status) {
            return Ok(None);
        }
        let caller = AuthenticatedPrincipal::thread(child.clone(), member.trust_partition);
        let input = crate::wake::child_result_post(&board, status, &result.summary, &result.key());
        let request = (caller.idempotency_key(), input.client_request_id.clone());
        let author = BoardPrincipal::Member {
            member_id: member.member_id.clone(),
        };
        let posted = handle.idempotency.contains_key(&request)
            || (recovering
                && !(handle.events_between(
                    handle.header.retained_from_seq.max(1),
                    handle.state.high_water,
                    1,
                    &self.stats,
                    |e| e.author == author && e.client_request_id.as_ref() == Some(&request.1),
                )?)
                .is_empty());
        Ok(Some((caller, (!posted).then_some(input))))
    }

    /// The principal `child` posts on `owner`'s board with: its active membership there, on a
    /// writable board. None when the board does not exist, is read only, or `child` is not an
    /// active member. Creates nothing.
    pub fn member_principal(
        &self,
        owner: &ThreadId,
        child: &ThreadId,
    ) -> BoardResult<Option<AuthenticatedPrincipal>> {
        let Some(handle) = self.handle(&BoardId::for_owner(owner))? else {
            return Ok(None);
        };
        let handle = handle.lock().map_err(poisoned)?;
        let member = (handle.state.thread_members.get(child))
            .and_then(|id| handle.state.members.get(id))
            .filter(|member| member.active);
        Ok(match (member, handle.ensure_writable()) {
            (Some(member), Ok(())) => Some(AuthenticatedPrincipal::thread(
                child.clone(),
                member.trust_partition,
            )),
            _ => None,
        })
    }

    /// Owners of every board under the threads folder, for the host's startup reconciliation. Reads
    /// folder entries only; opens and creates nothing.
    pub fn board_owners(&self) -> BoardResult<Vec<ThreadId>> {
        let entries = match std::fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        let mut owners = Vec::new();
        for entry in entries {
            let Some(owner) = entry?.file_name().to_str().map(ThreadId::new) else {
                continue;
            };
            if BoardLayout::for_owner(&self.root, &owner).is_ok_and(|l| l.journal.is_file()) {
                owners.push(owner);
            }
        }
        owners.sort();
        Ok(owners)
    }

    /// The wakes a board still owes: queued deliveries and parked waiters with a matching event
    /// (every waiter on a tombstoned board), one per thread and event ([crate::wake::merge_wakes], as
    /// a post hands them over). Each stays owed until [Self::confirm_wake].
    pub fn owed_wakes(&self, board: &BoardId) -> BoardResult<Vec<BoardWake>> {
        self.with_board(board, |handle| {
            let waiters = handle.pending_wake_events(&self.stats)?;
            Ok(merged_wakes(board, &handle.pending_deliveries(), waiters))
        })
    }

    /// The earliest parked wait on each board opened by startup reconciliation.
    pub fn wait_deadlines(&self) -> BoardResult<Vec<(BoardId, u64)>> {
        let handles: Vec<_> = self
            .boards
            .lock()
            .map_err(poisoned)?
            .open
            .values()
            .cloned()
            .collect();
        let mut alarms = Vec::new();
        for handle in handles {
            let handle = handle.lock().map_err(poisoned)?;
            if let Some(at) = handle.state.waiters.values().map(|w| w.expires_at_ms).min() {
                alarms.push((handle.board_id.clone(), at));
            }
        }
        Ok(alarms)
    }

    /// Recheck the journal under the board lock at the deadline. A superseded wait
    /// is gone, and a timely match awaiting confirmation still owns its original wake.
    pub fn deadline_wakes(&self, board: &BoardId) -> BoardResult<(Vec<BoardWake>, Option<u64>)> {
        self.with_board(board, |handle| {
            let now = self.clock.now_ms();
            let mut next = None;
            let (mut wakes, mut matched) = (Vec::new(), Vec::new());
            for waiter in handle.state.waiters.values() {
                if waiter.expires_at_ms > now {
                    next = Some(waiter.expires_at_ms.min(next.unwrap_or(u64::MAX)));
                    continue;
                }
                let Some(member) = handle.state.members.get(&waiter.member_id) else {
                    continue;
                };
                if !member.active || member.membership_generation != waiter.membership_generation {
                    continue;
                }
                let thread = &member.thread_key;
                let event = match handle.state.tombstoned {
                    true => None,
                    false => handle.waiter_match(waiter, member, &self.stats)?,
                };
                if handle.state.tombstoned || event.is_some() {
                    matched.push((waiter.clone(), thread.clone(), event));
                } else {
                    wakes.push(BoardWake::timeout(board, waiter, thread));
                }
            }
            // A timely match keeps the wake it is owed, merged with its event's delivery as a post
            // and a restart hand it over, so it carries a request id the thread may already hold.
            if !matched.is_empty() {
                matched.sort_by(|a, b| a.0.waiter_id.cmp(&b.0.waiter_id));
                let due: HashSet<_> = matched.iter().map(|(w, ..)| w.waiter_id.clone()).collect();
                let covers = |c: &WakeConfirm| {
                    matches!(c, WakeConfirm::Waiter(w) if due.contains(&w.waiter_id))
                };
                let owed = merged_wakes(board, &handle.pending_deliveries(), matched);
                wakes.extend(owed.into_iter().filter(|wake| {
                    std::iter::once(&wake.confirm).chain(&wake.also).any(covers)
                }));
            }
            Ok((wakes, next))
        })
    }

    /// Pins `thread`'s results to wake `owner` (an explicit request to be woken by them), whether or
    /// not the owner has a board yet; creates no board. Durable (fsynced) before it returns.
    pub fn pin_wake(&self, owner: &ThreadId, thread: &ThreadId) -> BoardResult<()> {
        let mut file = (std::fs::OpenOptions::new().create(true).append(true))
            .open(Self::pins_path(&self.root, owner)?)?;
        std::io::Write::write_all(
            &mut file,
            format!(
                "{}
",
                thread.as_str()
            )
            .as_bytes(),
        )?;
        file.sync_all()?;
        Ok(())
    }

    /// Whether [Self::pin_wake] pinned `thread` for `owner`.
    fn pinned(root: &std::path::Path, owner: &ThreadId, thread: &ThreadId) -> BoardResult<bool> {
        match std::fs::read_to_string(Self::pins_path(root, owner)?) {
            Ok(text) => Ok(text.lines().any(|line| line == thread.as_str())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    /// `<threads root>/<owner>/board-pins`: beside the board folder, so a pin holds before a board
    /// exists and writing one creates no board.
    fn pins_path(root: &std::path::Path, owner: &ThreadId) -> BoardResult<PathBuf> {
        let layout = BoardLayout::for_owner(root, owner)?;
        Ok(layout.dir.with_file_name("board-pins"))
    }

    /// Every wake the boards under the threads folder still owe (startup reconciliation). A board that
    /// cannot be read is skipped; it is tried again at the next start.
    pub fn all_owed_wakes(&self) -> BoardResult<Vec<BoardWake>> {
        let owners = self.board_owners()?;
        let owed = owners
            .iter()
            .map(|owner| self.owed_wakes(&BoardId::for_owner(owner)));
        Ok(owed.filter_map(Result::ok).flatten().collect())
    }

    /// Confirms a wake whose input is durably in its thread's log: the wakes folded into it first,
    /// then its own, stopping at the first error. Whatever a crash or an error leaves owed merges
    /// back to this wake's request id, which the thread already logged, so it is never a second input.
    pub fn confirm_wake(&self, wake: &BoardWake) -> BoardResult<()> {
        self.confirm_folded(wake)?;
        self.confirm_one(&wake.board_id, &wake.confirm)
    }

    /// Confirms only the wakes folded into `wake` ([BoardWake::also]), in order.
    pub fn confirm_folded(&self, wake: &BoardWake) -> BoardResult<()> {
        (wake.also.iter()).try_for_each(|confirm| self.confirm_one(&wake.board_id, confirm))
    }

    fn confirm_one(&self, board: &BoardId, confirm: &WakeConfirm) -> BoardResult<()> {
        match confirm {
            WakeConfirm::Delivery(d) => {
                (self.mark_accepted(board, &d.event_id, &d.member_id)).map(|_| ())
            }
            WakeConfirm::Timeout(w) => {
                (self.close_waiter(board, &w.waiter_id, "expired")).map(drop)
            }
            WakeConfirm::Waiter(w) => (self.close_waiter(board, &w.waiter_id, "woken")).map(drop),
            WakeConfirm::Doorbell => Ok(()),
        }
    }
    /// Shell-budgeted mailbox read capped at 24,000 UTF-8 bytes with urgent/wake prioritization,
    /// leaving overflow events unread and returning a continuation hint.
    pub fn read_mail_batch(
        &self,
        caller: &AuthenticatedPrincipal,
        input: &BoardReadInput,
    ) -> BoardResult<crate::mail_batch::BoardMailBatchResult> {
        self.with_board(&input.board_id, |board| {
            board.read_mail_batch(caller, input, &self.stats)
        })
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
        boards.refuse_closed(&board)?;
        // The board folder is made with its parents: never bring a deleted thread's folder back.
        let has_thread = || layout.dir.parent().is_some_and(std::path::Path::is_dir);
        if boards.was_deleted(&board) && !has_thread() {
            return Err(BoardError::NotFound);
        }
        let existing = match boards.open.get(&board) {
            Some(handle) => Some(Arc::clone(handle)),
            None if layout.journal.is_file() => {
                let handle = self.reopen(layout.clone(), owner)?;
                boards.open.insert(board.clone(), Arc::clone(&handle));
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
        let handle = Arc::new(Mutex::new(handle));
        boards.open.insert(board, handle);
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

    fn read_mail_batch(
        &self,
        caller: &AuthenticatedPrincipal,
        input: &BoardReadInput,
    ) -> BoardResult<crate::mail_batch::BoardMailBatchResult> {
        self.read_mail_batch(caller, input)
    }

    fn post(
        &self,
        caller: &AuthenticatedPrincipal,
        input: &BoardPostInput,
        admission: &dyn AttachmentAdmission,
    ) -> BoardResult<PostOutcome> {
        // A satisfied synchronous wait keeps its wait-for edge until the host confirms the wake
        // (close_waiter), so a crossed wait is still refused while the thread is blocked.
        self.with_board(&input.board_id, |board| {
            let (now, at) = self.now();
            let before = board.state.high_water;
            let result = board.post(caller, input, admission, now, at, &self.stats);
            if input.kind == goat2_contracts::BoardEventKind::Done
                && let Some(thread) = caller.thread_key()
                && thread != &board.owner
                && board.state.high_water > before
            {
                self.graph()?.remove_on_board(thread, &board.board_id);
            }
            result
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
        self.with_board(&input.board_id, |board| board.join(input, caller, now, at))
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
                self.graph()?.remove_on_board(&thread, &board.board_id);
            }
            Ok(result)
        })
    }

    fn channel(
        &self,
        caller: &AuthenticatedPrincipal,
        input: &BoardChannelInput,
    ) -> BoardResult<BoardChannelResult> {
        self.with_board(&input.board_id, |board| {
            board.channel(caller, input, self.now().1)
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
                    graph.remove_on_board(&member.thread_key, board);
                }
            }
            Ok(expired)
        })
    }

    fn cancel_sync_wait(&self, caller_thread: &ThreadId) {
        let Ok(boards) = self.boards.lock() else {
            return;
        };
        let handles: Vec<Shared> = boards.open.values().cloned().collect();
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
                graph.remove_on_board(caller_thread, &board.board_id);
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
        self.with_board(&input.board_id, |board| {
            board.ack(caller, input, at, &self.stats)
        })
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
            let mut target = high_water
                .saturating_sub(retain_last)
                .saturating_add(1)
                .max(handle.header.retained_from_seq);
            if let Some(needed) = handle.oldest_needed_seq() {
                target = target.min(needed.max(handle.header.retained_from_seq));
            }
            if target > handle.header.retained_from_seq {
                handle.compact(target, &self.stats)?;
            }
            Ok(handle.header.retained_from_seq)
        });
        if result.is_err() {
            // Drop the handle so the next use reopens the board and finishes or undoes the swap.
            if let Ok(mut boards) = self.boards.lock() {
                boards.open.remove(board);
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
                self.graph()?.remove_on_board(&thread, board);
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

/// Deliveries, then waiters with the event that satisfied each, merged one per thread and event.
fn merged_wakes(
    board: &BoardId,
    deliveries: &[crate::DeliveryIntent],
    waiters: Vec<(
        BoardWaiterView,
        ThreadId,
        Option<goat2_contracts::BoardEventId>,
    )>,
) -> Vec<BoardWake> {
    let deliveries = deliveries.iter().map(|d| BoardWake::delivery(board, d));
    let waiters = (waiters.iter()).map(|(w, t, e)| BoardWake::waiter(board, w, t, e.as_ref()));
    crate::wake::merge_wakes(deliveries.chain(waiters).collect())
}
