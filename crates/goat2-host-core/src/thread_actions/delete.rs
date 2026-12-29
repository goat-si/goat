//! Hard and soft-delete (7-day recovery receipt) thread deletion paths on [`Host`].

use goat2_contracts::{LogEvent, ThreadId, ThreadKind};
use tokio::sync::mpsc::UnboundedSender;

use super::{
    ActiveReceiptGuard, DELETE_AFTER_RECEIPT_PAUSE, DELETED_THREADS_DIR, IdleDelete,
    THREAD_DELETE_RECEIPT_RETENTION_DAYS, ThreadDeleteReceipt, fallback_thread_created_from_card,
    finalize_delete_receipt, format_ms, internal_refusal, now_ms, persist_delete_snapshot,
    rollback_delete_receipt, rules, thread_not_found,
};
use crate::api::Reason;
use crate::core::Host;
use crate::core::actor::{Msg, Refusal};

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

impl Host {
    /// Delete a thread. When `GOAT2_SOFT_DELETE_RECEIPTS` is enabled, delegates to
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
        self.delete_thread_dispatch(id, None).await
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
            .map_err(|_| internal_refusal("the deletion task stopped"))?
    }

    async fn delete_idle_thread_inner(
        &self,
        id: &ThreadId,
        idle: IdleDelete,
    ) -> Result<Option<ThreadDeleteReceipt>, Refusal> {
        {
            let mut reservations = self
                .child_reservations()
                .lock()
                .map_err(|_| internal_refusal("child reservations lock is poisoned"))?;
            if reservations.get(id).copied().unwrap_or(0) != 0 {
                return Err(Refusal::passing(
                    Reason::NotAllowed,
                    "Stop the thread and wait for its child start before deleting it",
                ));
            }
            reservations.insert(id.clone(), usize::MAX);
        }
        let _guard = DeleteChildGuard { host: self, id };
        self.delete_thread_dispatch(id, Some(idle)).await
    }

    async fn delete_thread_dispatch(
        &self,
        id: &ThreadId,
        idle: Option<IdleDelete>,
    ) -> Result<Option<ThreadDeleteReceipt>, Refusal> {
        if self.soft_delete_receipts_enabled() {
            Box::pin(self.delete_thread_with_receipt_inner(id, idle))
                .await
                .map(Some)
        } else {
            Box::pin(self.delete_thread_hard_inner(id, idle))
                .await
                .map(|()| None)
        }
    }

    /// Asks the thread's actor to accept deletion and returns its sender so the caller retires
    /// the exact actor instance once store deletion completes (or fails).
    async fn begin_actor_delete(
        &self,
        id: &ThreadId,
        idle: Option<IdleDelete>,
    ) -> Result<UnboundedSender<Msg>, Refusal> {
        if self.inner.store.card(id).is_none() {
            return Err(thread_not_found());
        }
        let actor = self.actor(id).ok_or_else(thread_not_found)?;
        let (reply, answer) = tokio::sync::oneshot::channel();
        actor
            .send(match idle {
                Some(idle) => Msg::DeleteIdle(idle, reply),
                None => Msg::Delete(reply),
            })
            .map_err(|_| thread_not_found())?;
        answer
            .await
            .unwrap_or_else(|_| Err(internal_refusal("the thread's actor stopped")))?;
        Ok(actor)
    }

    /// Settles cell-journal fencing after `delete_published`: unfences when the card stayed live
    /// (failed delete), or purges the fenced cell state once the card is gone.
    fn settle_cell_journal_after_delete(&self, id: &ThreadId) -> Result<(), Refusal> {
        let journals = self.inner.screen.cell_journals();
        let res = if self.inner.store.card(id).is_some() {
            journals.unfence_thread(id.as_str())
        } else {
            journals.purge_fenced_thread(id.as_str())
        };
        res.map_err(|error| internal_refusal(format!("thread cell-state cleanup pending: {error}")))
    }

    /// Releases host-level runtime resources belonging to a deleted thread once its card is gone.
    async fn cleanup_deleted_thread(
        &self,
        id: &ThreadId,
        had_worktree: bool,
        detach_artifacts: bool,
    ) {
        self.inner
            .forge
            .project_scripts()
            .stop_all_for_thread(id)
            .await;
        self.forget_thread(id);
        if detach_artifacts {
            // Deleted for good: its artifacts stay, detached from it.
            self.detach_gone_artifact_threads_async().await;
        }
        let terminals = self.inner.files.terminals().clone();
        let thread_id = id.clone();
        let terminal_cleanup = tokio::spawn(async move {
            if let Err(err) = terminals.close_thread(thread_id.as_str()).await {
                tracing::warn!(
                    thread_id = %thread_id,
                    error = %err,
                    "failed to close terminals for deleted thread"
                );
            }
        });
        self.track(&terminal_cleanup);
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
        let actor = self.begin_actor_delete(id, idle).await?;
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
            return Err(internal_refusal(format!(
                "could not fence thread cell state: {error}"
            )));
        }
        let (seq, result) = self.delete_published(id);
        self.retire_actor(id, &actor);
        let cleanup = self.settle_cell_journal_after_delete(id);
        if seq.is_some() || result.is_ok() {
            self.cleanup_deleted_thread(id, had_worktree, true).await;
        }
        cleanup?;
        match (seq, result) {
            (_, Ok(())) => Ok(()),
            (Some(_), Err(err)) => Err(internal_refusal(format!(
                "the thread was deleted but not all of it reached the disk: {err}"
            ))),
            (None, Err(err)) => Err(internal_refusal(format!(
                "the thread could not be deleted: {err}"
            ))),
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
        // The actor that takes the delete is the one retired below (never a newer one).
        let actor = self.begin_actor_delete(id, idle).await?;
        let card = self.inner.store.card(id).ok_or_else(thread_not_found)?;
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
                return Err(internal_refusal(format!(
                    "could not read thread history before soft-delete: {err}"
                )));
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
                return Err(internal_refusal(message));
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
            return Err(internal_refusal(format!(
                "could not fence thread cell state: {error}"
            )));
        }
        let (seq, result) = self.delete_published(id);
        drop(board_closed);
        self.retire_actor(id, &actor);
        let cleanup = self.settle_cell_journal_after_delete(id);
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
            self.cleanup_deleted_thread(id, had_worktree, false).await;
        }
        cleanup?;
        match (seq, result) {
            (_, Ok(())) => Ok(receipt),
            (Some(_), Err(err)) => Err(internal_refusal(format!(
                "the thread was deleted but not all of it reached the disk: {err}"
            ))),
            // Nothing changed in the store: roll back snapshot and receipt cleanly.
            (None, Err(err)) => {
                let rollback_snapshot = receipt.snapshot_dir.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    rollback_delete_receipt(&data_dir, &receipt_id, &rollback_snapshot, true);
                })
                .await;
                Err(internal_refusal(format!(
                    "the thread could not be deleted: {err}"
                )))
            }
        }
    }
}
