//! Soft-delete recovery receipt listing, reconciliation, purging, pruning, and thread restore.

use goat2_contracts::{
    BOT_CHAT_TABS_MAX, BotChatTab, BotId, LogEvent, ThreadCard, ThreadId, ThreadKind,
};

use super::{
    ActiveReceiptGuard, RECEIPTS_LOCK, ThreadDeleteReceipt, ThreadRestoreBundle,
    bundle_restored_bot_tab, copy_dir_contained, fallback_thread_created_from_card, format_ms,
    internal_refusal, is_bot_chat_tab_bundle, is_receipt_expired, is_receipt_op_active, now_ms,
    peek_restore_bot_id, peek_restore_bundle, prune_and_read_delete_receipts_locked,
    prune_expired_delete_receipts, purge_delete_receipt_locked, read_delete_receipts,
    read_recovery_bundle, reconcile_delete_receipts_locked_with, refuse, remove_snapshot_checked,
    write_delete_receipts,
};
use crate::api::Reason;
use crate::core::Host;
use crate::core::actor::Refusal;

impl Host {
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
                internal_refusal(format!("could not reconcile delete receipts: {err}"))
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
        .map_err(|err| internal_refusal(format!("list task failed for delete receipts: {err}")))?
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
                internal_refusal(format!("purge task failed for delete receipt: {err}"))
            })?
    }

    fn purge_delete_receipt_blocking(&self, receipt_id: &str) -> Result<(), Refusal> {
        let _guard = RECEIPTS_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let data_dir = &self.inner.opts.data_dir;
        self.reconcile_delete_receipts_for_host_locked()
            .map_err(|err| {
                internal_refusal(format!("could not reconcile delete receipts: {err}"))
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
        prune_expired_delete_receipts(&self.inner.opts.data_dir, now_ms)
            .map_err(|err| internal_refusal(format!("could not prune delete receipts: {err}")))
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
        .map_err(|err| internal_refusal(format!("restore task failed for delete receipt: {err}")))?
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
            return Err(internal_refusal(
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
            internal_refusal(format!("could not re-attach restored bot chat tab: {err}"))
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
        let mut receipts = read_delete_receipts(data_dir)
            .map_err(|err| internal_refusal(format!("could not read delete receipts: {err}")))?;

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
                internal_refusal(format!("could not finalize delete receipt: {err}"))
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
                    internal_refusal(format!(
                        "Thread restored but failed to update delete receipt: {err}"
                    ))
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
                internal_refusal(format!("could not clear interrupted restore intent: {err}"))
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

        let journals = self.inner.screen.cell_journals();
        journals
            .fence_thread(receipt.thread_id.as_str())
            .map_err(|e| {
                internal_refusal(format!(
                    "could not fence thread cell state for restore: {e}"
                ))
            })?;
        journals
            .purge_fenced_thread(receipt.thread_id.as_str())
            .map_err(|e| internal_refusal(format!("thread cell-state cleanup pending: {e}")))?;

        let (snapshot_dir, bundle) = read_recovery_bundle(data_dir, &receipt, receipt_id)?;

        // V (goat2_win_store_write_gate #39/#40): on a read-only store or an unsupported volume
        // nothing is staged (no folder, no copy, no intent); the refusal names the move hint.
        if let Some(message) = self.inner.store.write_refusal() {
            return Err(internal_refusal(format!(
                "Could not restore thread {}: {message}",
                receipt.thread_id
            )));
        }

        // Validate bot chat-tab restore eligibility BEFORE committing to the store so restoring a
        // soft-deleted bot chat tab never creates an orphaned ThreadKind::Bot thread or exceeds
        // BOT_CHAT_TABS_MAX.
        let restore_bot_id = self.validate_bot_tab_restore(&bundle, locked_bot_id, max_bot_tabs)?;

        // Persist durable restore intent BEFORE publishing into the thread store so a crash
        // between index commit and receipt update reconciles cleanly on startup or retry.
        receipts[pos].restore_in_progress = true;
        write_delete_receipts(data_dir, &receipts).map_err(|err| {
            internal_refusal(format!(
                "could not persist restore intent for \"{receipt_id}\": {err}"
            ))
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
                return Err(internal_refusal(format!(
                    "Could not prepare threads directory for restore: {err}"
                )));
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
                    return Err(internal_refusal(format!(
                        "Could not restore thread {}: {err}",
                        receipt.thread_id
                    )));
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
                return Err(internal_refusal(format!(
                    "Could not recreate thread {}: {err}",
                    receipt.thread_id
                )));
            }
            if !replay_events.is_empty()
                && let Err(err) = self.append_replay(&receipt.thread_id, replay_events)
            {
                let _ = self.delete_published(&receipt.thread_id);
                clear_restore_intent(&mut receipts);
                return Err(internal_refusal(format!(
                    "Could not replay restored thread events: {err}"
                )));
            }
            match self.inner.store.card(&receipt.thread_id) {
                Some(card) => card,
                None => {
                    clear_restore_intent(&mut receipts);
                    return Err(internal_refusal(format!(
                        "Restored thread {} did not appear in store.",
                        receipt.thread_id
                    )));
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
            let _ = journals.unfence_thread(receipt.thread_id.as_str());
            return Err(internal_refusal(format!(
                "Thread restored but failed to update delete receipt: {err}"
            )));
        }

        journals
            .unfence_thread(receipt.thread_id.as_str())
            .map_err(|e| {
                internal_refusal(format!(
                    "thread restored but cell state remains fenced: {e}"
                ))
            })?;

        Ok(restored_card)
    }
}
