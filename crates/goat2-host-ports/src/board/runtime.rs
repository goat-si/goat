//! [HostBoardRuntime]: the host's board, opened once per host over its threads folder. It owns the
//! file store, the [BoardService] the MCP router and WebSocket handlers call, the [BoardEffectHub]
//! committed changes fan out through, and the attachment admission over the owner threads' files.
//! Opening it touches nothing on disk; a board folder appears only when a board is created.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use goat2_board::store::{BoardStore, FileBoardStore};
use goat2_board::{
    AuthenticatedPrincipal, BoardEffectiveWakePolicy, BoardError, BoardResult, Clock, SystemClock,
};
use goat2_contracts::{BoardId, BoardMembersInput, BoardSummary, BoardTrustPartition, ThreadId};

use super::{
    AttachmentBlobIndex, BoardEffectHub, BoardEffects, BoardService, BoardServiceResult,
    StoreBoardService, ThreadBlobAttachments,
};

/// The host's board store, service, effect hub and attachment admission.
pub struct HostBoardRuntime {
    threads_root: PathBuf,
    service: Arc<StoreBoardService<FileBoardStore>>,
    effects: Arc<BoardEffectHub>,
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
            threads_root,
            service,
            effects,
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

    /// Writes every open board's snapshot (clean shutdown). The journal is already durable, so a
    /// host that stops without this only replays the journal on the next open.
    pub fn flush(&self) -> BoardResult<()> {
        self.store().flush()
    }
}
