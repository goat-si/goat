//! Host `thread_actions` module (lane P5-T).
//! Pure rules, promotion validation, and delete-receipt persistence live in `goat2_host_ports::thread_actions`.

/// Settlement and snooze rules over card fields (pure logic, in goat2-host-ports).
pub use goat2_host_ports::thread_rules as rules;
mod move_project;
#[cfg(test)]
mod move_project_tests;
pub(crate) mod timers;
pub mod title;
pub use goat2_host_kit::title_prompt;

#[cfg(test)]
mod tests;

use std::path::Path;

use goat2_contracts::{
    BOT_CHAT_TABS_MAX, BotChatTab, BotId, LogEvent, ThreadCard, ThreadEnvMode, ThreadId,
    ThreadKind, ThreadStatus,
};

use crate::api::Reason;
use crate::core::Host;
use crate::core::actor::{Msg, Refusal};
pub use goat2_host_ports::thread_actions::*;

/// Blocks child reservations until the parent's deletion has committed or failed.
struct DeleteChildGuard<'a> {
    host: &'a Host,
    id: &'a ThreadId,
}

impl Drop for DeleteChildGuard<'_> {
    fn drop(&mut self) {
        let mut reservations = self
            .host
            .child_reservations()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if reservations.get(self.id) == Some(&usize::MAX) {
            reservations.remove(self.id);
        }
    }
}

/// Persisted soft-delete recovery receipts and thread promotion on [`Host`].
impl Host {
    /// Run a thread action in the thread's actor and return the card after it.
    pub async fn organize(&self, id: &ThreadId, op: OrganizeOp) -> Result<ThreadCard, Refusal> {
        let is_settle = matches!(op, OrganizeOp::Settle { .. });
        let card = crate::core::commands::ask(self, id, |tx| Msg::Organize(op, tx)).await?;
        if is_settle {
            let devices = self.devices().clone();
            let tid = id.clone();
            let device_cleanup = tokio::spawn(async move {
                devices.release_thread(tid.as_str()).await;
            });
            self.track(&device_cleanup);
        }
        Ok(card)
    }

    pub(crate) fn is_thread_running(&self, id: &ThreadId) -> bool {
        self.runtime_of(id).and_then(|rt| rt.active_run).is_some()
            || self
                .inner
                .store
                .card(id)
                .is_some_and(|card| card.status == ThreadStatus::Running)
    }

    fn has_active_local_thread_for_root(
        &self,
        workspace_root: &Path,
        exclude_id: &ThreadId,
    ) -> bool {
        let target_real =
            std::fs::canonicalize(workspace_root).unwrap_or_else(|_| workspace_root.to_path_buf());
        for card in self.inner.store.cards() {
            if card.id == *exclude_id || card.archived_at.is_some() {
                continue;
            }
            let Some(ws) = &card.workspace else {
                continue;
            };
            if ws.mode != ThreadEnvMode::Local {
                continue;
            }
            let card_root = Path::new(&ws.root);
            let card_real =
                std::fs::canonicalize(card_root).unwrap_or_else(|_| card_root.to_path_buf());
            if card_real != target_real {
                continue;
            }
            if card.status == ThreadStatus::Running
                || self
                    .runtime_of(&card.id)
                    .and_then(|rt| rt.active_run)
                    .is_some()
            {
                return true;
            }
        }
        false
    }

    /// Cuts a thread off its parent or launcher for good (#7242): the link on its card, the launch
    /// binding and the completion wakes. Nothing is owed to the old owner after this answers, so
    /// it can be deleted. Refused where the link carries limits ([detach::decide]).
    ///
    /// Lock order as `thread.unwatch`: the owner's wake admission lock (no wake is on its way to
    /// its mailbox), then its caller fence (no call of its run is acting on this thread as its
    /// own). The caller holds no thread's fence.
    pub async fn detach_thread(
        &self,
        id: &ThreadId,
        ceiling: Option<goat2_contracts::RuntimeMode>,
    ) -> Result<ThreadCard, Refusal> {
        let missing = || Refusal::new(Reason::ThreadNotFound, "thread not found");
        let card = self.inner.store.card(id).ok_or_else(missing)?;
        // Refused before any lock: without a link there is no owner to order against.
        detach::decide(&card, false, ceiling.as_ref())?;
        let owner = detach::link_owner(&card).ok_or_else(missing)?;
        let fence = self.fence_lock(&owner);
        let card = {
            let admission = self.inner.mesh.remote_dispatch().wake_admission(&owner);
            let _admitted = admission.lock().await;
            // The fence only orders the send. Held for the answer, it could wait on this thread's
            // actor while that waits on a call that needs the owner's actor.
            let fenced = fence.lock().await;
            let sent =
                crate::core::commands::ask_send(self, id, |tx| Msg::Detach(ceiling, tx), |_| {})?;
            drop(fenced);
            sent.await?
        };
        // A round the old parent still counts as running ends there, also one a call of its run
        // registered meanwhile (it held the fence). Recorded only: it wakes nobody.
        let _fenced = fence.lock().await;
        let counted = |f: goat2_contracts::Fold| f.running_child_ids.contains(id);
        if self.inner.store.fold(&owner).is_some_and(counted) {
            let ended = LogEvent::ChildReported(detach::ended_round(&card));
            (self.append(&owner, vec![ended]))
                .map_err(|e| Refusal::new(Reason::Internal, e.to_string()))?;
        }
        Ok(card)
    }

    /// Promotes a thread's worktree branch into a target branch without switching the project
    /// root's checked-out branch.
    pub async fn promote_worktree_branch(
        &self,
        id: &ThreadId,
        req: PromoteRequest,
    ) -> Result<PromoteOutcome, Refusal> {
        let card = self
            .inner
            .store
            .card(id)
            .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found"))?;
        Box::pin(promote::promote_worktree_branch(
            &self.inner.opts.data_dir,
            &card,
            req,
            || self.is_thread_running(id),
            |root| self.has_active_local_thread_for_root(root, id),
        ))
        .await
    }

    /// Delete a thread. When [`SOFT_DELETE_RECEIPTS_ENV`] is enabled, delegates to
    /// [`Host::delete_thread_with_receipt`] to persist a 7-day recovery snapshot; otherwise
    /// performs a direct hard delete so deleting a thread immediately removes its folder.
    pub async fn delete_thread(&self, id: &ThreadId) -> Result<(), Refusal> {
        self.delete_thread_maybe_receipt(id).await.map(|_| ())
    }

    /// Delete a thread and return its 7-day soft-delete recovery receipt when soft-delete receipts
    /// are enabled (`None` when `GOAT2_SOFT_DELETE_RECEIPTS` or the host option opts out to hard
    /// delete; `host_status.softDeleteReceipts` reports the same [Host::soft_delete_receipts_enabled]).
    pub async fn delete_thread_maybe_receipt(
        &self,
        id: &ThreadId,
    ) -> Result<Option<ThreadDeleteReceipt>, Refusal> {
        if self.soft_delete_receipts_enabled() {
            Box::pin(self.delete_thread_with_receipt_inner(id, None))
                .await
                .map(Some)
        } else {
            Box::pin(self.delete_thread_hard_inner(id, None))
                .await
                .map(|()| None)
        }
    }

    /// Delete only an idle thread with no linked children. Children must be detached or deleted
    /// even when idle, since they can otherwise be resumed concurrently with this deletion.
    pub async fn delete_idle_thread_maybe_receipt(
        &self,
        id: &ThreadId,
        idle: IdleDelete,
    ) -> Result<Option<ThreadDeleteReceipt>, Refusal> {
        // A disconnected caller must not release the reservation while its mailbox deletion
        // continues. The owned task keeps the guard through the store operation.
        let host = self.clone();
        let id = id.clone();
        tokio::spawn(async move { host.delete_idle_thread_inner(&id, idle).await })
            .await
            .map_err(|_| Refusal::new(Reason::Internal, "the deletion task stopped"))?
    }

    async fn delete_idle_thread_inner(
        &self,
        id: &ThreadId,
        idle: IdleDelete,
    ) -> Result<Option<ThreadDeleteReceipt>, Refusal> {
        {
            let mut reservations = self.child_reservations().lock().map_err(|_| {
                Refusal::new(Reason::Internal, "child reservations lock is poisoned")
            })?;
            if reservations.get(id).copied().unwrap_or(0) != 0 {
                return Err(Refusal::passing(
                    Reason::NotAllowed,
                    "Stop the thread and wait for its child start before deleting it",
                ));
            }
            reservations.insert(id.clone(), usize::MAX);
        }
        let _guard = DeleteChildGuard { host: self, id };
        if self.soft_delete_receipts_enabled() {
            Box::pin(self.delete_thread_with_receipt_inner(id, Some(idle)))
                .await
                .map(Some)
        } else {
            Box::pin(self.delete_thread_hard_inner(id, Some(idle)))
                .await
                .map(|()| None)
        }
    }

    /// Hard-deletes a thread immediately without creating a 7-day soft-delete recovery receipt.
    /// Used when soft-delete receipts are disabled and when rolling back a failed internal create.
    pub async fn delete_thread_hard(&self, id: &ThreadId) -> Result<(), Refusal> {
        Box::pin(self.delete_thread_hard_inner(id, None)).await
    }

    async fn delete_thread_hard_inner(
        &self,
        id: &ThreadId,
        idle: Option<IdleDelete>,
    ) -> Result<(), Refusal> {
        if self.inner.store.card(id).is_none() {
            return Err(Refusal::new(
                crate::api::Reason::ThreadNotFound,
                "thread not found",
            ));
        }
        let not_found = || Refusal::new(crate::api::Reason::ThreadNotFound, "thread not found");
        let actor = self.actor(id).ok_or_else(not_found)?;
        let (reply, answer) = tokio::sync::oneshot::channel();
        actor
            .send(match idle {
                Some(idle) => Msg::DeleteIdle(idle, reply),
                None => Msg::Delete(reply),
            })
            .map_err(|_| not_found())?;
        answer.await.unwrap_or_else(|_| {
            Err(Refusal::new(
                crate::api::Reason::Internal,
                "the thread's actor stopped",
            ))
        })?;
        let had_worktree = self
            .inner
            .store
            .card(id)
            .and_then(|c| c.workspace)
            .and_then(|w| w.worktree_path)
            .is_some();
        if let Err(error) = self
            .inner
            .screen
            .cell_journals()
            .begin_thread_delete(id.as_str())
        {
            self.retire_actor(id, &actor);
            return Err(Refusal::new(
                Reason::Internal,
                format!("could not fence thread cell state: {error}"),
            ));
        }
        let (seq, result) = self.delete_published(id);
        self.retire_actor(id, &actor);
        let cleanup = if self.inner.store.card(id).is_some() {
            self.inner
                .screen
                .cell_journals()
                .unfence_thread(id.as_str())
        } else {
            self.inner
                .screen
                .cell_journals()
                .purge_fenced_thread(id.as_str())
        };
        if seq.is_some() || result.is_ok() {
            self.inner
                .forge
                .project_scripts()
                .stop_all_for_thread(id)
                .await;
            self.forget_thread(id);
            // Deleted for good: its artifacts stay, detached from it.
            self.detach_gone_artifact_threads_async().await;
            let terminals = self.inner.files.terminals().clone();
            let thread_id = id.clone();
            let cleanup = tokio::spawn(async move {
                if let Err(err) = terminals.close_thread(thread_id.as_str()).await {
                    tracing::warn!(
                        thread_id = %thread_id,
                        error = %err,
                        "failed to close terminals for deleted thread"
                    );
                }
            });
            self.track(&cleanup);
            let devices = self.inner.screen.devices().clone();
            let device_thread_id = id.clone();
            let device_cleanup = tokio::spawn(async move {
                devices.release_thread(device_thread_id.as_str()).await;
            });
            self.track(&device_cleanup);
            if had_worktree
                && crate::worktree::cleanup_run::rules(&self.inner.settings.get())
                    .is_some_and(|r| r.worktree_on_delete)
            {
                self.inner.forge.storage_cleanup().request_sweep();
            }
        }
        if let Err(error) = cleanup {
            return Err(Refusal::new(
                Reason::Internal,
                format!("thread cell-state cleanup pending: {error}"),
            ));
        }
        match (seq, result) {
            (_, Ok(())) => Ok(()),
            (Some(_), Err(err)) => Err(Refusal::new(
                crate::api::Reason::Internal,
                format!("the thread was deleted but not all of it reached the disk: {err}"),
            )),
            (None, Err(err)) => Err(Refusal::new(
                crate::api::Reason::Internal,
                format!("the thread could not be deleted: {err}"),
            )),
        }
    }

    /// Delete a thread, persisting a 7-day recovery snapshot and returning its
    /// [`ThreadDeleteReceipt`]. If deleting from the store fails before removing the card, the
    /// snapshot and receipt are rolled back cleanly.
    pub async fn delete_thread_with_receipt(
        &self,
        id: &ThreadId,
    ) -> Result<ThreadDeleteReceipt, Refusal> {
        Box::pin(self.delete_thread_with_receipt_inner(id, None)).await
    }

    async fn delete_thread_with_receipt_inner(
        &self,
        id: &ThreadId,
        idle: Option<IdleDelete>,
    ) -> Result<ThreadDeleteReceipt, Refusal> {
        if self.inner.store.card(id).is_none() {
            return Err(Refusal::new(
                crate::api::Reason::ThreadNotFound,
                "thread not found",
            ));
        }
        let not_found = || Refusal::new(crate::api::Reason::ThreadNotFound, "thread not found");
        // The actor that takes the delete is the one retired below (never a newer one).
        let actor = self.actor(id).ok_or_else(not_found)?;
        let (reply, answer) = tokio::sync::oneshot::channel();
        actor
            .send(match idle {
                Some(idle) => Msg::DeleteIdle(idle, reply),
                None => Msg::Delete(reply),
            })
            .map_err(|_| not_found())?;
        answer.await.unwrap_or_else(|_| {
            Err(Refusal::new(
                crate::api::Reason::Internal,
                "the thread's actor stopped",
            ))
        })?;

        let card = self.inner.store.card(id).ok_or_else(not_found)?;
        let had_worktree = card
            .workspace
            .as_ref()
            .and_then(|w| w.worktree_path.as_ref())
            .is_some();

        // Snapshot thread store folder and event log BEFORE calling delete_published.
        let receipt_id = format!("del_{}", uuid::Uuid::new_v4().simple());
        let deleted_ms = now_ms();
        let expires_ms = deleted_ms + THREAD_DELETE_RECEIPT_RETENTION_DAYS * rules::DAY_MS;
        let data_dir = self.inner.opts.data_dir.clone();
        let snapshot_dir = data_dir.join(DELETED_THREADS_DIR).join(&receipt_id);

        let lines = match self.inner.store.read_after(id, 0) {
            Ok(lines) => lines,
            Err(err) => {
                self.retire_actor(id, &actor);
                return Err(Refusal::new(
                    Reason::Internal,
                    format!("could not read thread history before soft-delete: {err}"),
                ));
            }
        };
        let mut events: Vec<LogEvent> = lines.into_iter().map(|line| line.event).collect();
        if !events
            .iter()
            .any(|event| matches!(event, LogEvent::ThreadCreated(_)))
        {
            events.insert(
                0,
                LogEvent::ThreadCreated(Box::new(fallback_thread_created_from_card(&card))),
            );
        }

        let mut receipt = ThreadDeleteReceipt {
            receipt_id: receipt_id.clone(),
            thread_id: id.clone(),
            title: (!card.title.is_empty()).then(|| card.title.clone()),
            project_id: card.project_id.clone(),
            workspace_root: card.workspace.as_ref().map(|w| w.root.clone()),
            worktree_path: card
                .workspace
                .as_ref()
                .and_then(|w| w.worktree_path.clone()),
            branch: card.workspace.as_ref().and_then(|w| w.branch.clone()),
            deleted_at: format_ms(deleted_ms),
            expires_at: format_ms(expires_ms),
            snapshot_dir: snapshot_dir.to_string_lossy().into_owned(),
            restored_at: None,
            delete_in_progress: true,
            restore_in_progress: false,
            snapshot_purged: false,
        };

        // Mark this receipt as actively deleting for the full duration of the delete transaction
        // so concurrent reads/purges never mistake `delete_in_progress` for a crashed delete.
        let _active_delete_guard = ActiveReceiptGuard::enter(receipt_id.clone());

        // Record whether this thread is an actual bot chat tab (never a channel conversation,
        // unlinked channel thread, child/side-chat, or primary session thread) so restore only
        // re-attaches genuine chat tabs to BotProfile.chat_tabs.
        let was_bot_chat_tab = card.kind == ThreadKind::Bot
            && card.parent.is_none()
            && card.side_chat_of.is_none()
            && !goat2_contracts::is_external_channel_thread_id(id.as_str())
            && !goat2_contracts::is_unlinked_external_channel_thread_id(id.as_str())
            && card.bot_id.as_ref().is_some_and(|bot_id| {
                self.bot(bot_id)
                    .is_some_and(|b| b.chat_tabs.iter().any(|t| t.thread_id == *id))
            });

        // Run blocking filesystem snapshot copy and fail-closed receipt persistence off the async runtime.
        // The thread's board is closed for the copy and stays closed until the delete is done.
        let persist_result = {
            let data_dir = data_dir.clone();
            let snapshot_dir = snapshot_dir.clone();
            let (store, thread_id) = (self.inner.store.clone(), id.clone());
            let board = self.board().clone();
            let card_clone = card.clone();
            let receipt_clone = receipt.clone();
            tokio::task::spawn_blocking(move || {
                let closed = (board.close_for_delete(&thread_id))
                    .map_err(|err| format!("the thread could not be deleted: {err}"))?;
                persist_delete_snapshot(
                    &*store,
                    &thread_id,
                    data_dir,
                    snapshot_dir,
                    card_clone,
                    events,
                    was_bot_chat_tab,
                    receipt_clone,
                    deleted_ms,
                )
                .map(|()| closed)
            })
            .await
            .map_err(|err| format!("soft-delete persistence task failed: {err}"))
            .and_then(|res| res)
        };
        let board_closed = match persist_result {
            Ok(closed) => closed,
            Err(message) => {
                self.retire_actor(id, &actor);
                return Err(Refusal::new(Reason::Internal, message));
            }
        };

        let delete_pause = DELETE_AFTER_RECEIPT_PAUSE
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(id);
        if let Some((reached, release)) = delete_pause {
            reached.wait().await;
            release.wait().await;
        }

        // The deleted actor still holds the id (and refuses everything) through the store delete,
        // so a concurrent command never spawns a replacement for a card that still exists.
        if let Err(error) = self
            .inner
            .screen
            .cell_journals()
            .begin_thread_delete(id.as_str())
        {
            self.retire_actor(id, &actor);
            let rollback_snapshot = receipt.snapshot_dir.clone();
            let _ = tokio::task::spawn_blocking(move || {
                rollback_delete_receipt(&data_dir, &receipt_id, &rollback_snapshot, false);
            })
            .await;
            return Err(Refusal::new(
                Reason::Internal,
                format!("could not fence thread cell state: {error}"),
            ));
        }
        let (seq, result) = self.delete_published(id);
        drop(board_closed);
        self.retire_actor(id, &actor);
        let cleanup = if self.inner.store.card(id).is_some() {
            self.inner
                .screen
                .cell_journals()
                .unfence_thread(id.as_str())
        } else {
            self.inner
                .screen
                .cell_journals()
                .purge_fenced_thread(id.as_str())
        };
        // The host's other state for the thread goes only once its card is gone; after a failed
        // delete the thread is still there, and a fresh actor may already be using it.
        if seq.is_some() || result.is_ok() {
            // Live card is now removed from the store: clear durable delete_in_progress intent.
            receipt.delete_in_progress = false;
            let finalize_data_dir = data_dir.clone();
            let finalize_receipt_id = receipt_id.clone();
            let _ = tokio::task::spawn_blocking(move || {
                finalize_delete_receipt(&finalize_data_dir, &finalize_receipt_id);
            })
            .await;
            self.inner
                .forge
                .project_scripts()
                .stop_all_for_thread(id)
                .await;
            self.forget_thread(id);
            let terminals = self.inner.files.terminals().clone();
            let thread_id = id.clone();
            let cleanup = tokio::spawn(async move {
                if let Err(err) = terminals.close_thread(thread_id.as_str()).await {
                    tracing::warn!(
                        thread_id = %thread_id,
                        error = %err,
                        "failed to close terminals for deleted thread"
                    );
                }
            });
            self.track(&cleanup);
            let devices = self.inner.screen.devices().clone();
            let device_thread_id = id.clone();
            let device_cleanup = tokio::spawn(async move {
                devices.release_thread(device_thread_id.as_str()).await;
            });
            self.track(&device_cleanup);
            if had_worktree
                && crate::worktree::cleanup_run::rules(&self.inner.settings.get())
                    .is_some_and(|r| r.worktree_on_delete)
            {
                self.inner.forge.storage_cleanup().request_sweep();
            }
        }
        if let Err(error) = cleanup {
            return Err(Refusal::new(
                Reason::Internal,
                format!("thread cell-state cleanup pending: {error}"),
            ));
        }
        match (seq, result) {
            (_, Ok(())) => Ok(receipt),
            (Some(_), Err(err)) => Err(Refusal::new(
                crate::api::Reason::Internal,
                format!("the thread was deleted but not all of it reached the disk: {err}"),
            )),
            // Nothing changed in the store: roll back snapshot and receipt cleanly.
            (None, Err(err)) => {
                let rollback_snapshot = receipt.snapshot_dir.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    rollback_delete_receipt(&data_dir, &receipt_id, &rollback_snapshot, true);
                })
                .await;
                Err(Refusal::new(
                    crate::api::Reason::Internal,
                    format!("the thread could not be deleted: {err}"),
                ))
            }
        }
    }

    fn reconcile_delete_receipts_for_host_locked(&self) -> std::io::Result<()> {
        reconcile_delete_receipts_locked_with(
            &self.inner.opts.data_dir,
            self.inner.store.as_ref(),
            self.inner.screen.cell_journals(),
            |bot_id, thread_id| match self.bot(bot_id) {
                Some(_) => self.attach_restored_bot_tab(bot_id, thread_id).is_ok(),
                None => true,
            },
        )
    }

    /// Reconciles any crashed mid-restore bot chat-tab receipt once bots are loaded on startup,
    /// re-attaching the restored thread to `BotProfile.chat_tabs` before finalizing its receipt.
    pub(crate) fn reconcile_restored_bot_tab_receipts(&self) {
        let _guard = RECEIPTS_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        if let Err(err) = self.reconcile_delete_receipts_for_host_locked() {
            tracing::warn!(%err, "could not reconcile restored bot chat-tab receipts on startup");
        }
    }

    /// Whether `receipt_id` refers to a soft-deleted `ThreadKind::Bot` conversation (chat tab,
    /// session thread, or bot channel thread), used by `bot_writes::protected` to enforce Fleet
    /// Hub write fencing and replication on `Command::RestoreDeletedThread`.
    pub(crate) fn receipt_targets_bot_thread(&self, receipt_id: &str) -> bool {
        peek_restore_bundle(&self.inner.opts.data_dir, receipt_id)
            .is_some_and(|bundle| bundle.card.kind == ThreadKind::Bot)
    }

    /// Lists non-expired soft-delete recovery receipts after retrying retired-snapshot cleanup
    /// and pruning expired entries whose snapshots are confirmed removed.
    pub fn list_delete_receipts(&self) -> Result<Vec<ThreadDeleteReceipt>, Refusal> {
        let _guard = RECEIPTS_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let data_dir = &self.inner.opts.data_dir;
        self.reconcile_delete_receipts_for_host_locked()
            .map_err(|err| {
                Refusal::new(
                    Reason::Internal,
                    format!("could not reconcile delete receipts: {err}"),
                )
            })?;
        prune_and_read_delete_receipts_locked(data_dir)
    }

    /// Lists non-expired, unrestored soft-delete recovery receipts sorted newest first,
    /// performing blocking filesystem I/O off the async runtime.
    pub async fn list_active_delete_receipts(&self) -> Result<Vec<ThreadDeleteReceipt>, Refusal> {
        let host = self.clone();
        tokio::task::spawn_blocking(move || {
            let mut receipts: Vec<ThreadDeleteReceipt> = host
                .list_delete_receipts()?
                .into_iter()
                .filter(|r| {
                    r.restored_at.is_none() && !r.restore_in_progress && !r.delete_in_progress
                })
                .collect();
            receipts.sort_by(|a, b| {
                b.deleted_at
                    .cmp(&a.deleted_at)
                    .then_with(|| b.receipt_id.cmp(&a.receipt_id))
            });
            Ok(receipts)
        })
        .await
        .map_err(|err| {
            Refusal::new(
                Reason::Internal,
                format!("list task failed for delete receipts: {err}"),
            )
        })?
    }

    /// Permanently removes a soft-delete recovery receipt and its on-disk snapshot before
    /// the 7-day retention window expires, performing blocking filesystem I/O off the async
    /// runtime.
    pub async fn purge_delete_receipt(&self, receipt_id: &str) -> Result<(), Refusal> {
        let host = self.clone();
        let receipt_id = receipt_id.to_owned();
        tokio::task::spawn_blocking(move || host.purge_delete_receipt_blocking(&receipt_id))
            .await
            .map_err(|err| {
                Refusal::new(
                    Reason::Internal,
                    format!("purge task failed for delete receipt: {err}"),
                )
            })?
    }

    fn purge_delete_receipt_blocking(&self, receipt_id: &str) -> Result<(), Refusal> {
        let _guard = RECEIPTS_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let data_dir = &self.inner.opts.data_dir;
        self.reconcile_delete_receipts_for_host_locked()
            .map_err(|err| {
                Refusal::new(
                    Reason::Internal,
                    format!("could not reconcile delete receipts: {err}"),
                )
            })?;
        purge_delete_receipt_locked(data_dir, receipt_id)?;
        // The thread is gone for good now: its artifacts stay, detached from it.
        self.detach_gone_artifact_threads_locked();
        Ok(())
    }

    /// Looks up a single non-expired soft-delete recovery receipt by id.
    pub fn get_delete_receipt(
        &self,
        receipt_id: &str,
    ) -> Result<Option<ThreadDeleteReceipt>, Refusal> {
        let receipts = self.list_delete_receipts()?;
        Ok(receipts.into_iter().find(|r| r.receipt_id == receipt_id))
    }

    /// Prunes expired soft-delete receipts at `now_ms`, removing their expired snapshot folders.
    pub fn prune_expired_delete_receipts(&self, now_ms: i64) -> Result<usize, Refusal> {
        let _guard = RECEIPTS_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        prune_expired_delete_receipts(&self.inner.opts.data_dir, now_ms).map_err(|err| {
            Refusal::new(
                Reason::Internal,
                format!("could not prune delete receipts: {err}"),
            )
        })
    }

    /// Restores a soft-deleted thread from its 7-day recovery receipt back into the live store,
    /// performing blocking filesystem I/O off the async runtime.
    pub async fn restore_deleted_thread(&self, receipt_id: &str) -> Result<ThreadCard, Refusal> {
        self.restore_deleted_thread_with_bot_tab_cap(receipt_id, BOT_CHAT_TABS_MAX)
            .await
    }

    /// [Self::restore_deleted_thread] with an explicit bot chat-tab cap (tests).
    pub async fn restore_deleted_thread_with_bot_tab_cap(
        &self,
        receipt_id: &str,
        max_bot_tabs: usize,
    ) -> Result<ThreadCard, Refusal> {
        // Held until the thread is back: a disconnect waits for it and then finds the thread.
        let _change = self.purge_changes().await;
        if self.purge_unfinished() {
            return Err(Refusal::new(
                Reason::NotAllowed,
                "A connector is being disconnected. Restore this conversation once that is done.",
            ));
        }
        let host = self.clone();
        let receipt_id = receipt_id.to_owned();
        let peek_dir = host.inner.opts.data_dir.clone();
        let peek_id = receipt_id.clone();
        let bot_id = tokio::task::spawn_blocking(move || peek_restore_bot_id(&peek_dir, &peek_id))
            .await
            .ok()
            .flatten();
        // Serialize restoring a bot chat tab with bot lifecycle commands (bot_chat_tab,
        // archive_bot, delete_bot) so cap checks and re-attachment cannot race them.
        let _lifecycle = match bot_id.as_ref() {
            Some(id) => Some(crate::bot::commands::lock_bot_lifecycle(id).await),
            None => None,
        };
        tokio::task::spawn_blocking(move || {
            let card =
                host.restore_deleted_thread_blocking(&receipt_id, bot_id.as_ref(), max_bot_tabs)?;
            host.board().thread_restored(&card.id);
            Ok(card)
        })
        .await
        .map_err(|err| {
            Refusal::new(
                Reason::Internal,
                format!("restore task failed for delete receipt: {err}"),
            )
        })?
    }

    fn validate_bot_tab_restore(
        &self,
        bundle: &ThreadRestoreBundle,
        locked_bot_id: Option<&BotId>,
        max_bot_tabs: usize,
    ) -> Result<Option<BotId>, Refusal> {
        if !is_bot_chat_tab_bundle(bundle) {
            return Ok(None);
        }
        let card = &bundle.card;
        let Some(bot_id) = card.bot_id.as_ref() else {
            return Err(Refusal::new(
                Reason::NotAllowed,
                "cannot restore an orphaned bot chat tab without a botId",
            ));
        };
        if locked_bot_id != Some(bot_id) {
            return Err(Refusal::new(
                Reason::Internal,
                "bot lifecycle lock mismatch while restoring bot chat",
            ));
        }
        // Use `roster_bot` (not local `bot`) so Hub-managed non-owner, frozen, or retired
        // profiles fail closed just like `bot_chat_tab`.
        let Some(bot) = self.roster_bot(bot_id) else {
            return Err(Refusal::new(
                Reason::BotNotFound,
                "cannot restore a chat because its bot no longer exists",
            ));
        };
        if bot.archived_at.is_some() {
            return Err(Refusal::new(
                Reason::NotAllowed,
                "restore the bot before restoring one of its deleted chats",
            ));
        }
        if card.id != bot.session_thread_id {
            let live = bot
                .chat_tabs
                .iter()
                .filter(|t| t.thread_id != card.id && self.inner.store.card(&t.thread_id).is_some())
                .count();
            if live >= max_bot_tabs {
                return Err(Refusal::new(
                    Reason::NotAllowed,
                    format!(
                        "cannot restore this chat because the bot already keeps {max_bot_tabs} chats; delete an old chat first"
                    ),
                ));
            }
        }
        Ok(Some(bot_id.clone()))
    }

    fn attach_restored_bot_tab(&self, bot_id: &BotId, thread_id: &ThreadId) -> Result<(), Refusal> {
        let updated = crate::bot::registry::update_bot_if(self, bot_id, |b| {
            let before = b.chat_tabs.clone();
            b.chat_tabs.retain(|t| {
                t.thread_id == *thread_id || self.inner.store.card(&t.thread_id).is_some()
            });
            if b.session_thread_id != *thread_id {
                if let Some(existing) = b.chat_tabs.iter_mut().find(|t| t.thread_id == *thread_id) {
                    existing.closed_at = None;
                } else {
                    b.chat_tabs.push(BotChatTab {
                        thread_id: thread_id.clone(),
                        closed_at: None,
                    });
                }
            }
            b.chat_tabs != before
        })
        .map_err(|err| {
            Refusal::new(
                Reason::Internal,
                format!("could not re-attach restored bot chat tab: {err}"),
            )
        })?;
        if updated.is_none() {
            return Err(Refusal::new(
                Reason::BotNotFound,
                "cannot restore a chat because its bot no longer exists",
            ));
        }
        Ok(())
    }

    fn restore_deleted_thread_blocking(
        &self,
        receipt_id: &str,
        locked_bot_id: Option<&BotId>,
        max_bot_tabs: usize,
    ) -> Result<ThreadCard, Refusal> {
        let _guard = RECEIPTS_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let data_dir = &self.inner.opts.data_dir;
        let now = now_ms();
        let mut receipts = read_delete_receipts(data_dir).map_err(|err| {
            Refusal::new(
                Reason::Internal,
                format!("could not read delete receipts: {err}"),
            )
        })?;

        let Some(pos) = receipts.iter().position(|r| r.receipt_id == receipt_id) else {
            return Err(Refusal::new(
                Reason::InvalidRequest,
                format!("Delete receipt \"{receipt_id}\" was not found."),
            ));
        };

        // Refuse if this receipt is currently being deleted or restored by another in-flight call.
        if is_receipt_op_active(receipt_id) {
            return Err(refuse(format!(
                "Delete receipt \"{receipt_id}\" has an operation currently in progress."
            )));
        }

        // Reconcile an interrupted delete on this receipt before restoring: if the live thread
        // still exists, roll back the orphaned delete receipt; if the live thread is gone,
        // finalize the receipt as active and proceed.
        if receipts[pos].delete_in_progress {
            if self.inner.store.card(&receipts[pos].thread_id).is_some() {
                if remove_snapshot_checked(data_dir, &receipts[pos].snapshot_dir, receipt_id)
                    .is_ok()
                {
                    receipts.remove(pos);
                    let _ = write_delete_receipts(data_dir, &receipts);
                }
                return Err(Refusal::new(
                    Reason::InvalidRequest,
                    format!("Delete receipt \"{receipt_id}\" was not found."),
                ));
            }
            receipts[pos].delete_in_progress = false;
            write_delete_receipts(data_dir, &receipts).map_err(|err| {
                Refusal::new(
                    Reason::Internal,
                    format!("could not finalize delete receipt: {err}"),
                )
            })?;
        }
        let _active_restore_guard = ActiveReceiptGuard::enter(receipt_id.to_owned());

        // Reconcile an interrupted restore of this receipt before rejecting an existing live card:
        // if the host crashed after committing the card index but before updating the receipt,
        // retry completes receipt finalization and returns the restored card idempotently.
        if receipts[pos].restore_in_progress {
            if let Some(live_card) = self.inner.store.card(&receipts[pos].thread_id) {
                if let Some(bot_id) = bundle_restored_bot_tab(data_dir, &receipts[pos].snapshot_dir)
                    && self.roster_bot(&bot_id).is_some()
                {
                    self.attach_restored_bot_tab(&bot_id, &live_card.id)?;
                }
                receipts[pos].restore_in_progress = false;
                if receipts[pos].restored_at.is_none() {
                    receipts[pos].restored_at = Some(format_ms(now));
                }
                if !receipts[pos].snapshot_purged
                    && remove_snapshot_checked(data_dir, &receipts[pos].snapshot_dir, receipt_id)
                        .is_ok()
                {
                    receipts[pos].snapshot_purged = true;
                }
                write_delete_receipts(data_dir, &receipts).map_err(|err| {
                    Refusal::new(
                        Reason::Internal,
                        format!("Thread restored but failed to update delete receipt: {err}"),
                    )
                })?;
                let _ = self
                    .inner
                    .screen
                    .cell_journals()
                    .unfence_thread(live_card.id.as_str());
                return Ok(live_card);
            }
            receipts[pos].restore_in_progress = false;
            write_delete_receipts(data_dir, &receipts).map_err(|err| {
                Refusal::new(
                    Reason::Internal,
                    format!("could not clear interrupted restore intent: {err}"),
                )
            })?;
        }
        let receipt = receipts[pos].clone();

        if receipt.restored_at.is_some() {
            return Err(refuse(format!(
                "Delete receipt \"{receipt_id}\" has already been restored."
            )));
        }
        if is_receipt_expired(&receipt, now) {
            let _ = prune_expired_delete_receipts(data_dir, now);
            return Err(refuse(format!(
                "Delete receipt \"{receipt_id}\" has expired and can no longer be restored."
            )));
        }
        if self.inner.store.card(&receipt.thread_id).is_some() {
            return Err(refuse(format!(
                "Thread {} already exists and cannot be overwritten by restore.",
                receipt.thread_id
            )));
        }

        self.inner
            .screen
            .cell_journals()
            .fence_thread(receipt.thread_id.as_str())
            .map_err(|e| {
                Refusal::new(
                    Reason::Internal,
                    format!("could not fence thread cell state for restore: {e}"),
                )
            })?;
        self.inner
            .screen
            .cell_journals()
            .purge_fenced_thread(receipt.thread_id.as_str())
            .map_err(|e| {
                Refusal::new(
                    Reason::Internal,
                    format!("thread cell-state cleanup pending: {e}"),
                )
            })?;

        let (snapshot_dir, bundle) = read_recovery_bundle(data_dir, &receipt, receipt_id)?;

        // V (goat2_win_store_write_gate #39/#40): on a read-only store or an unsupported volume
        // nothing is staged (no folder, no copy, no intent); the refusal names the move hint.
        if let Some(message) = self.inner.store.write_refusal() {
            return Err(Refusal::new(
                Reason::Internal,
                format!("Could not restore thread {}: {message}", receipt.thread_id),
            ));
        }

        // Validate bot chat-tab restore eligibility BEFORE committing to the store so restoring a
        // soft-deleted bot chat tab never creates an orphaned ThreadKind::Bot thread or exceeds
        // BOT_CHAT_TABS_MAX.
        let restore_bot_id = self.validate_bot_tab_restore(&bundle, locked_bot_id, max_bot_tabs)?;

        // Persist durable restore intent BEFORE publishing into the thread store so a crash
        // between index commit and receipt update reconciles cleanly on startup or retry.
        receipts[pos].restore_in_progress = true;
        write_delete_receipts(data_dir, &receipts).map_err(|err| {
            Refusal::new(
                Reason::Internal,
                format!("could not persist restore intent for \"{receipt_id}\": {err}"),
            )
        })?;

        let clear_restore_intent = |receipts: &mut [ThreadDeleteReceipt]| {
            receipts[pos].restore_in_progress = false;
            let _ = write_delete_receipts(data_dir, receipts);
        };

        // Stage the full original thread folder (goat.jsonl, sealed segments, blobs/, assets.json,
        // uploads/) inside threads/.restore-staging-* and publish it via a single atomic rename
        // so original log epoch, sequence boundaries (fork inherited history), timestamps, and
        // attachments stay intact and an interrupted restore never strands a partial live thread.
        let snapshot_files = snapshot_dir.join("thread-files");
        let restored_card = if snapshot_files.join("goat.jsonl").exists() {
            let threads_dir = data_dir.join("threads");
            if let Err(err) = std::fs::create_dir_all(&threads_dir) {
                clear_restore_intent(&mut receipts);
                return Err(Refusal::new(
                    Reason::Internal,
                    format!("Could not prepare threads directory for restore: {err}"),
                ));
            }
            let staging_dir = threads_dir.join(format!(
                ".restore-staging-{}-{}",
                receipt.thread_id.as_str(),
                uuid::Uuid::new_v4().simple()
            ));
            if let Err((reason, msg)) =
                copy_dir_contained(&snapshot_dir, &snapshot_files, &staging_dir)
            {
                let _ = std::fs::remove_dir_all(&staging_dir);
                clear_restore_intent(&mut receipts);
                return Err(Refusal::new(reason, msg));
            }
            match self
                .inner
                .store
                .restore_from_staged_dir(&receipt.thread_id, &staging_dir)
            {
                Ok(card) => card,
                Err(err) => {
                    let _ = std::fs::remove_dir_all(&staging_dir);
                    clear_restore_intent(&mut receipts);
                    return Err(Refusal::new(
                        Reason::Internal,
                        format!("Could not restore thread {}: {err}", receipt.thread_id),
                    ));
                }
            }
        } else {
            // Fallback only for synthetic snapshots without thread-files/goat.jsonl.
            let mut events_iter = bundle.events.into_iter();
            let created = match events_iter.next() {
                Some(LogEvent::ThreadCreated(created)) => *created,
                _ => fallback_thread_created_from_card(&bundle.card),
            };
            let replay_events: Vec<LogEvent> = events_iter
                .filter(|event| match event {
                    LogEvent::ThreadCreated(_) | LogEvent::Checkpoint(_) => false,
                    LogEvent::ChildStarted(cs) => self
                        .inner
                        .store
                        .card(&cs.child_thread_id)
                        .and_then(|c| c.parent)
                        .is_some_and(|p| p.thread_id == receipt.thread_id),
                    _ => true,
                })
                .collect();
            if let Err(err) = self.create(&receipt.thread_id, created) {
                clear_restore_intent(&mut receipts);
                return Err(Refusal::new(
                    Reason::Internal,
                    format!("Could not recreate thread {}: {err}", receipt.thread_id),
                ));
            }
            if !replay_events.is_empty()
                && let Err(err) = self.append_replay(&receipt.thread_id, replay_events)
            {
                let _ = self.delete_published(&receipt.thread_id);
                clear_restore_intent(&mut receipts);
                return Err(Refusal::new(
                    Reason::Internal,
                    format!("Could not replay restored thread events: {err}"),
                ));
            }
            match self.inner.store.card(&receipt.thread_id) {
                Some(card) => card,
                None => {
                    clear_restore_intent(&mut receipts);
                    return Err(Refusal::new(
                        Reason::Internal,
                        format!(
                            "Restored thread {} did not appear in store.",
                            receipt.thread_id
                        ),
                    ));
                }
            }
        };

        if let Some(ref bot_id) = restore_bot_id
            && let Err(err) = self.attach_restored_bot_tab(bot_id, &restored_card.id)
        {
            let _ = self.delete_published(&receipt.thread_id);
            clear_restore_intent(&mut receipts);
            return Err(err);
        }

        receipts[pos].restore_in_progress = false;
        receipts[pos].restored_at = Some(format_ms(now));
        // Retire the consumed snapshot immediately; if removal transiently fails, `snapshot_purged`
        // remains false so startup, sweeps, and any later permanent delete retry cleanup.
        if remove_snapshot_checked(data_dir, &receipts[pos].snapshot_dir, receipt_id).is_ok() {
            receipts[pos].snapshot_purged = true;
        }
        if let Err(err) = write_delete_receipts(data_dir, &receipts) {
            let _ = self
                .inner
                .screen
                .cell_journals()
                .unfence_thread(receipt.thread_id.as_str());
            return Err(Refusal::new(
                Reason::Internal,
                format!("Thread restored but failed to update delete receipt: {err}"),
            ));
        }

        self.inner
            .screen
            .cell_journals()
            .unfence_thread(receipt.thread_id.as_str())
            .map_err(|e| {
                Refusal::new(
                    Reason::Internal,
                    format!("thread restored but cell state remains fenced: {e}"),
                )
            })?;

        Ok(restored_card)
    }

    /// One auto-settle pass over the card index with the host's quiet time (what the timer
    /// runs); returns how many threads it settled.
    pub async fn sweep_auto_settle(&self) -> usize {
        timers::sweep(self, self.inner.opts.auto_settle_after).await
    }

    /// One auto-settle pass with an explicit quiet time (tests and tools; the background sweep
    /// uses `HostOptions::auto_settle_after`).
    pub async fn sweep_auto_settle_after(&self, after: std::time::Duration) -> usize {
        timers::sweep(self, Some(after)).await
    }
}
