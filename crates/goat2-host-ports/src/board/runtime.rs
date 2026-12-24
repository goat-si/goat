//! [HostBoardRuntime]: the host's board, opened once per host over its threads folder. It owns the
//! file store, the [BoardService] the MCP router and WebSocket handlers call, the [BoardEffectHub]
//! committed changes fan out through, and the attachment admission over the owner threads' files.
//! Opening it touches nothing on disk; a board folder appears only when a board is created.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use goat2_board::store::{BoardStore, ClosedBoard, FileBoardStore};
use goat2_board::{
    AuthenticatedPrincipal, BoardEffectiveWakePolicy, BoardError, BoardResult, BoardStallTracker,
    Clock, StallDecision, StallMonitorConfig, StallSnapshot, SystemClock, diagnose_stall,
};
use goat2_contracts::{
    BoardId, BoardMemberStatus, BoardMembersInput, BoardStatusMember, BoardStatusResult,
    BoardSummary, BoardTrustPartition, ThreadId,
};

use super::{
    AttachmentBlobIndex, BoardEffectHub, BoardEffects, BoardService, BoardServiceResult,
    StoreBoardService, ThreadBlobAttachments,
};

/// The host's board store, service, effect hub, attachment admission, and 0-token stall tracker.
pub struct HostBoardRuntime {
    threads_root: PathBuf,
    service: Arc<StoreBoardService<FileBoardStore>>,
    effects: Arc<BoardEffectHub>,
    stall_tracker: Mutex<BoardStallTracker>,
    stall_notify: Arc<tokio::sync::Notify>,
}

impl HostBoardRuntime {
    /// The runtime over `threads_root` (`<data dir>/threads`, the thread store's folder), on the
    /// system clock; attachments resolve through `attachments` (the host's upload records). Creates
    /// nothing.
    pub fn open(
        threads_root: PathBuf,
        attachments: Arc<dyn AttachmentBlobIndex>,
    ) -> BoardResult<Self> {
        Self::open_with_clock(threads_root, attachments, Arc::new(SystemClock))
    }

    /// [Self::open] on another clock (tests).
    pub fn open_with_clock(
        threads_root: PathBuf,
        attachments: Arc<dyn AttachmentBlobIndex>,
        clock: Arc<dyn Clock>,
    ) -> BoardResult<Self> {
        let store = Arc::new(FileBoardStore::open(threads_root.clone(), clock)?);
        let effects = Arc::new(BoardEffectHub::new());
        let attachments = Arc::new(ThreadBlobAttachments::new(
            threads_root.clone(),
            attachments,
        ));
        let service = Arc::new(StoreBoardService::new(store, attachments, effects.clone()));
        Ok(Self {
            stall_tracker: Mutex::new(BoardStallTracker::with_threads_root(threads_root.clone())),
            threads_root,
            service,
            effects,
            stall_notify: Arc::new(tokio::sync::Notify::new()),
        })
    }

    /// The folder boards live under (`<threads root>/<owner>/board/`).
    pub fn threads_root(&self) -> &Path {
        &self.threads_root
    }

    /// The file store, for host work the port does not cover (membership of spawned children,
    /// pending deliveries and wakes, waiter expiry). Its calls block on disk: from async code run
    /// them through [Self::with_store].
    pub fn store(&self) -> &Arc<FileBoardStore> {
        self.service.store()
    }

    /// The typed board service.
    pub fn service(&self) -> &Arc<StoreBoardService<FileBoardStore>> {
        &self.service
    }

    /// The board service as the port trait object.
    pub fn service_dyn(&self) -> Arc<dyn BoardService> {
        self.service.clone()
    }

    /// The hub committed posts and tombstones fan out through; host listeners register here.
    pub fn effects(&self) -> &Arc<BoardEffectHub> {
        &self.effects
    }

    /// Runs a store operation on the blocking pool, with errors as the wire reports them.
    pub async fn with_store<T, F>(&self, op: F) -> BoardServiceResult<T>
    where
        T: Send + 'static,
        F: FnOnce(&FileBoardStore) -> BoardResult<T> + Send + 'static,
    {
        self.service.run(op).await
    }

    /// Reconcile just the board whose alarm fired. Pen waiters have no local actor
    /// and their push wake expires at this same deadline. Local inputs stay owed
    /// until confirmed, including across a transient refusal or a crash.
    pub async fn due_wakes(
        &self,
        board: BoardId,
        threads: Arc<dyn crate::store::ThreadStore>,
        recover: bool,
    ) -> BoardServiceResult<Vec<goat2_board::BoardWake>> {
        let key = board.clone();
        let (local, next) = self
            .with_store(move |store| {
                let (wakes, next) = store.deadline_wakes(&key)?;
                let mut local = Vec::new();
                for wake in wakes {
                    if threads.card(&wake.thread).is_some() {
                        local.push(wake);
                    } else {
                        store.confirm_wake(&wake)?;
                    }
                }
                if recover {
                    let due: std::collections::HashSet<_> =
                        local.iter().map(|w| w.request_id.clone()).collect();
                    local.extend(store.owed_wakes(&key)?.into_iter().filter(|wake| {
                        !due.contains(&wake.request_id) && threads.card(&wake.thread).is_some()
                    }));
                }
                Ok((local, next))
            })
            .await?;
        if let Some(at) = next {
            self.effects.waiter_parked(&board, at);
        }
        if !local.is_empty() {
            let now = crate::thread_rules::now_ms().max(0) as u64;
            self.effects.waiter_parked(&board, now + 5_000);
        }
        Ok(local)
    }

    /// Creates the owner thread's board (or returns the one it has) with the wake policy chosen for
    /// this run. The policy is stored with the board when it is first created and kept after that.
    pub async fn create_board(
        &self,
        owner: ThreadId,
        partition: BoardTrustPartition,
        wake: BoardEffectiveWakePolicy,
    ) -> BoardServiceResult<BoardSummary> {
        self.with_store(move |store| store.create_board(&owner, partition, wake))
            .await
    }

    /// A thread this host launched on another machine (`child`, acting in `child_partition`) uses
    /// the board of the thread that launched it (`owner`, in `owner_partition`): like a local
    /// child it is enrolled once, and the board is created when the owner has none yet. A child that
    /// was a member and left is not enrolled again (the store refuses; it joins explicitly), and one
    /// in another partition than the board is refused by the store.
    pub async fn enrol_remote_child(
        &self,
        owner: ThreadId,
        child: ThreadId,
        (child_partition, owner_partition): (BoardTrustPartition, BoardTrustPartition),
    ) -> BoardServiceResult<()> {
        self.with_store(move |store| {
            let board_id = BoardId::for_owner(&owner);
            let roster = BoardMembersInput {
                board_id: board_id.clone(),
                include_inactive: true,
            };
            match store.members(&AuthenticatedPrincipal::System, &roster) {
                Ok(found) if found.members.iter().any(|m| m.thread_key == child) => return Ok(()),
                Ok(_) => {}
                Err(BoardError::NotFound) => {
                    goat2_board::trust::check_join_partition(owner_partition, child_partition)?;
                    let wake = BoardEffectiveWakePolicy::for_new_board(None);
                    store.create_board(&owner, owner_partition, wake)?;
                }
                Err(error) => return Err(error),
            }
            store
                .add_child(&board_id, &child, child_partition)
                .map(drop)
        })
        .await
    }

    /// Prepares a remote child's `board.join` for its own launcher's board: if the board does not
    /// exist yet, validates the trust partition and join payload first so a refused join never
    /// creates an unused board, then creates the board without adding an implicit membership
    /// (letting `service.join` perform the `ExplicitJoin`). If the board already exists, this is a
    /// no-op so rejoin-after-leave semantics stay intact.
    pub async fn prepare_remote_join(
        &self,
        owner: ThreadId,
        input: goat2_contracts::BoardJoinInput,
        (child_partition, owner_partition): (BoardTrustPartition, BoardTrustPartition),
    ) -> BoardServiceResult<()> {
        self.with_store(move |store| {
            let board_id = BoardId::for_owner(&owner);
            let roster = BoardMembersInput {
                board_id,
                include_inactive: true,
            };
            match store.members(&AuthenticatedPrincipal::System, &roster) {
                Ok(_) => Ok(()),
                Err(BoardError::NotFound) => {
                    goat2_board::trust::check_join_partition(owner_partition, child_partition)?;
                    goat2_board::validate::validate_new_board_join_input(&input, child_partition)?;
                    let wake = BoardEffectiveWakePolicy::for_new_board(None);
                    store.create_board(&owner, owner_partition, wake).map(drop)
                }
                Err(error) => Err(error),
            }
        })
        .await
    }

    /// Auto-enrolls a newly launched remote child into its launcher's board ONLY when that board
    /// already exists (never creating an unused board at launch time).
    pub async fn enrol_remote_child_if_board_exists(
        &self,
        owner: ThreadId,
        child: ThreadId,
        (child_partition, _owner_partition): (BoardTrustPartition, BoardTrustPartition),
    ) -> BoardServiceResult<()> {
        self.with_store(move |store| {
            let board_id = BoardId::for_owner(&owner);
            let roster = BoardMembersInput {
                board_id: board_id.clone(),
                include_inactive: true,
            };
            match store.members(&AuthenticatedPrincipal::System, &roster) {
                Ok(found) if found.members.iter().any(|m| m.thread_key == child) => Ok(()),
                Ok(_) => store
                    .add_child(&board_id, &child, child_partition)
                    .map(drop),
                Err(BoardError::NotFound) => Ok(()),
                Err(error) => Err(error),
            }
        })
        .await
    }

    /// A launched thread that reports to its launcher's board (`reportDelivery: "inbox"`, B-14):
    /// enrolled like a remote child (the board is created `board_only` when the owner has none)
    /// and given the per-thread policy `board_only`, so its routine results are posted there and
    /// never wake the owner, whatever the board's own policy is.
    pub async fn enrol_inbox_child(
        &self,
        owner: ThreadId,
        child: ThreadId,
        parts: (BoardTrustPartition, BoardTrustPartition),
    ) -> BoardServiceResult<()> {
        let (o, c) = (owner.clone(), child.clone());
        if (self
            .with_store(move |store| store.member_principal(&o, &c))
            .await?)
            .is_some()
        {
            return Ok(());
        }
        self.enrol_remote_child(owner.clone(), child.clone(), parts)
            .await?;
        self.with_store(move |store| {
            let board = BoardId::for_owner(&owner);
            store.set_wake_policy(&board, BoardEffectiveWakePolicy::BoardOnly, Some(&child))
        })
        .await
    }

    /// Posts a launched thread's report (`status: summary`) on `owner`'s board as `child`'s
    /// membership, idempotent on `key` (B-14 inbox). True once it is there; false (wake instead)
    /// when `child` is not an active member of a writable board there, its membership was made in
    /// another trust partition than `partition` (its current one), or the post failed.
    pub async fn post_report(
        &self,
        (owner, child): (&ThreadId, &ThreadId),
        partition: BoardTrustPartition,
        status: crate::api::OriginReportStatus,
        summary: &str,
        key: &str,
    ) -> bool {
        let board = BoardId::for_owner(owner);
        let done = status == crate::api::OriginReportStatus::Completed;
        let input = goat2_board::wake::report_post(&board, status.as_str(), done, summary, key);
        let (o, c) = (owner.clone(), child.clone());
        let posted = match self.with_store(move |st| st.member_principal(&o, &c)).await {
            Ok(Some(member)) if member.partition() == partition => {
                self.service.post(&member, input).await.map(|_| true)
            }
            Ok(_) => Ok(false),
            Err(e) => Err(e),
        };
        posted
            .inspect_err(|e| tracing::warn!(%owner, %e, "inbox report post failed; waking"))
            .unwrap_or(false)
    }

    /// [Self::enrol_inbox_child] then [Self::post_report]: a report from a thread this host
    /// launched elsewhere. False (wake instead) when either step fails.
    pub async fn inbox_report(
        &self,
        (owner, child): (&ThreadId, &ThreadId),
        parts: (BoardTrustPartition, BoardTrustPartition),
        status: crate::api::OriginReportStatus,
        (summary, key): (&str, &str),
    ) -> bool {
        let enrolled = self.enrol_inbox_child(owner.clone(), child.clone(), parts);
        let post = self.post_report((owner, child), parts.0, status, summary, key);
        enrolled.await.is_ok() && post.await
    }

    /// `owner`'s thread is deleted and `closed` was its board: the stall monitor forgets it, and
    /// the wakes for the threads that waited on it are the caller's to hand over.
    pub fn thread_deleted(
        &self,
        owner: &ThreadId,
        closed: ClosedBoard,
    ) -> Vec<goat2_board::BoardWake> {
        self.note_board_tombstoned(&BoardId::for_owner(owner));
        closed.deleted()
    }

    /// A board that came back with its restored thread is watched for stalls again.
    pub fn watch_restored(&self, board: &BoardId, now_ms: u64) {
        if let Ok(Some(summary)) = self.store().summary(board)
            && !summary.tombstoned
            && summary.high_water > 0
        {
            self.note_board_post(board, summary.high_water, now_ms);
        }
    }

    /// Closes the files of every open board that the stall monitor does not watch and nobody waits
    /// on (the host's start opens them all, to find what they owe). Each opens again on use.
    pub async fn close_idle_boards(&self) -> BoardServiceResult<()> {
        let watched = self.active_stall_boards();
        self.with_store(move |store| {
            for board in store.open_boards() {
                if !watched.contains(&board) {
                    store.close_idle(&board)?;
                }
            }
            Ok(())
        })
        .await
    }

    /// Writes every open board's snapshot (clean shutdown). The journal is already durable, so a
    /// host that stops without this only replays the journal on the next open.
    pub fn flush(&self) -> BoardResult<()> {
        self.store().flush()
    }

    /// Updates the 0-token stall monitor thresholds (tests shrink grace/backoff/dormancy).
    pub fn set_stall_config(&self, config: StallMonitorConfig) {
        self.stall_tracker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .set_config(config);
        self.stall_notify.notify_one();
    }

    /// Current poll cadence for the host 0-token stall monitor task.
    pub fn stall_poll_interval(&self) -> Duration {
        let cfg = self
            .stall_tracker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .config();
        let half = (cfg.grace_ms / 2).min(cfg.alert_interval_ms / 2);
        Duration::from_millis(half.clamp(25, 5_000))
    }

    /// Records a committed board post so a dormant monitor auto-resumes and wakes.
    pub fn note_board_post(&self, board_id: &BoardId, high_water: u64, now_ms: u64) {
        self.stall_tracker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .on_board_post(board_id, high_water, now_ms);
        self.stall_notify.notify_one();
    }

    /// Removes a tombstoned board from the stall monitor.
    pub fn note_board_tombstoned(&self, board_id: &BoardId) {
        self.stall_tracker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .on_board_tombstoned(board_id);
    }

    /// Active (non-dormant) boards currently watched by the 0-token stall monitor.
    pub fn active_stall_boards(&self) -> Vec<BoardId> {
        self.stall_tracker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .active_boards()
    }

    /// Notifier that wakes the 0-token stall monitor when a board resumes or config changes.
    pub fn stall_notify(&self) -> &Arc<tokio::sync::Notify> {
        &self.stall_notify
    }

    /// Evaluates one enriched board snapshot against the 0-token stall tracker.
    pub fn evaluate_stall(&self, snapshot: &StallSnapshot, now_ms: u64) -> StallDecision {
        self.stall_tracker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .evaluate(snapshot, now_ms)
    }

    /// Computes live `BoardStatusResult` (roster with `working`/`waiting`/`done`/`muted`,
    /// `read_seq`, `last_post_seq`, `unread_count`, and deterministic stall diagnosis).
    pub async fn board_status(
        &self,
        host: &dyn crate::api::WsHost,
        board_id: &BoardId,
    ) -> BoardServiceResult<BoardStatusResult> {
        let id = board_id.clone();
        let (summary, mut snapshot) = self.with_store(move |st| st.stall_snapshot(&id)).await?;
        let owner = board_id.owner_thread_id();
        let mut local_host_name = None;
        let mut roster = Vec::with_capacity(snapshot.members.len());
        for m in &mut snapshot.members {
            let card = host.store().card(&m.thread_key);
            let working =
                m.active && !m.muted && card.as_ref().is_some_and(|c| c.active_run_id.is_some());
            m.working = working;
            m.held = host.board_thread_held(&m.thread_key);
            m.remote = card.is_none();
            let state = if working {
                BoardMemberStatus::Working
            } else if m.done {
                BoardMemberStatus::Done
            } else if m.muted {
                BoardMemberStatus::Muted
            } else {
                BoardMemberStatus::Waiting
            };
            let host_name = if card.is_some() {
                Some(
                    local_host_name
                        .get_or_insert_with(|| super::local_board_host(host))
                        .clone(),
                )
            } else {
                owner
                    .as_ref()
                    .and_then(|o| host.board_peer_name(o, &m.thread_key))
            };
            let visible_floor = m.joined_at_seq.saturating_sub(1);
            let unread_count = summary
                .high_water
                .saturating_sub(m.last_read_seq.max(visible_floor));
            roster.push(BoardStatusMember {
                member_id: m.member_id.clone(),
                thread_key: m.thread_key.clone(),
                is_owner: m.is_owner,
                alias: m.alias.clone(),
                host_name,
                state,
                muted: m.muted,
                read_seq: m.last_read_seq,
                last_post_seq: m.last_post_seq,
                unread_count,
                active: m.active,
            });
        }
        let diagnosis = diagnose_stall(&snapshot);
        let (alerts_sent, dormant) = self
            .stall_tracker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .state_for_high_water(board_id, snapshot.high_water);
        Ok(BoardStatusResult {
            board_id: board_id.clone(),
            summary,
            roster,
            stall: diagnosis.to_wire(alerts_sent, dormant),
        })
    }
}
