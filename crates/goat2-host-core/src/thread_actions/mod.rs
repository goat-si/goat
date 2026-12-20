//! Host `thread_actions` module (lane P5-T).
//! Pure rules, promotion validation, and delete-receipt persistence live in `goat2_host_ports::thread_actions`.

/// Settlement and snooze rules over card fields (pure logic, in goat2-host-ports).
pub use goat2_host_ports::thread_rules as rules;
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
use crate::worktree::git::{Git, GitOptions};
pub use goat2_host_ports::thread_actions::*;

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

    fn is_thread_running(&self, id: &ThreadId) -> bool {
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

    /// Promotes a child thread by detaching it from its parent into a top-level thread.
    ///
    /// Runs inside the thread's actor so the detach is ordered with runs and queue edits, writes a
    /// `thread.changed` clearing `parent` (and promoting `kind` from `worker` to `user`), updates
    /// the host runtime so the detached thread no longer counts against the former parent's child
    /// budget or wakes/reports to it, and stops any idle worker session.
    pub async fn promote_thread(&self, id: &ThreadId) -> Result<ThreadCard, Refusal> {
        crate::core::commands::ask(self, id, Msg::Promote).await
    }

    /// Promotes a thread's worktree branch into a target branch without switching the project
    /// root's checked-out branch.
    pub async fn promote_worktree_branch(
        &self,
        id: &ThreadId,
        req: PromoteRequest,
    ) -> Result<PromoteOutcome, Refusal> {
        Box::pin(self.promote_worktree_branch_inner(id, req)).await
    }

    async fn promote_worktree_branch_inner(
        &self,
        id: &ThreadId,
        req: PromoteRequest,
    ) -> Result<PromoteOutcome, Refusal> {
        let card = self
            .inner
            .store
            .card(id)
            .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found"))?;
        let running = self.is_thread_running(id);
        let plan = validate_promote_card(&card, running, &req)?;

        // Serialize all promotions against the same repository.
        let _project_lock = promote_lock_for(&plan.workspace_root).lock_owned().await;
        let git = Git::default();

        ensure_clean_checkout(&git, &plan.worktree_path, "Worktree").await?;
        if !plan.workspace_root.is_dir() {
            return Err(refuse(format!(
                "Project root checkout directory {} does not exist.",
                plan.workspace_root.display()
            )));
        }

        // Reject detached HEAD in workspace.root fail-closed.
        let root_branch_out = git
            .run(
                "thread.promote",
                &plan.workspace_root,
                &["symbolic-ref", "--quiet", "--short", "HEAD"],
                GitOptions {
                    allow_non_zero_exit: true,
                    ..Default::default()
                },
            )
            .await
            .map_err(|err| {
                refuse(format!(
                    "Could not inspect project root HEAD: {}",
                    err.detail
                ))
            })?;
        let root_branch = root_branch_out.stdout.trim().to_owned();
        if !root_branch_out.success() || root_branch.is_empty() {
            return Err(refuse(
                "Project root checkout is in detached HEAD state. Check out a branch before promoting."
                    .into(),
            ));
        }

        let target_branch = match plan.requested_target_branch {
            Some(explicit) => explicit,
            None => {
                let candidate = plan
                    .fallback_base_ref
                    .as_deref()
                    .and_then(|raw| raw.strip_prefix("refs/heads/").or(Some(raw)))
                    .filter(|b| !b.starts_with("refs/remotes/"));
                let mut resolved = None;
                if let Some(base) = candidate
                    && let Ok(clean) = validate_branch_name("Target", base)
                {
                    let exists = git
                        .lenient(
                            "thread.promote",
                            &plan.workspace_root,
                            &[
                                "rev-parse",
                                "--verify",
                                "--quiet",
                                "--end-of-options",
                                &format!("refs/heads/{clean}^{{commit}}"),
                            ],
                        )
                        .await
                        .is_ok_and(|s| !s.trim().is_empty());
                    if exists {
                        resolved = Some(clean);
                    }
                }
                match resolved {
                    Some(b) => b,
                    None => validate_branch_name("Target", &root_branch)?,
                }
            }
        };
        if target_branch == plan.source_branch {
            return Err(Refusal::new(
                Reason::InvalidRequest,
                format!("Source and target branch cannot both be \"{target_branch}\"."),
            ));
        }

        let updating_checked_out_root = root_branch == target_branch;
        if updating_checked_out_root {
            if self.has_active_local_thread_for_root(&plan.workspace_root, id) {
                return Err(refuse(format!(
                    "Another active local thread is running in {}. Stop it before promoting into \"{target_branch}\".",
                    plan.workspace_root.display()
                )));
            }
            ensure_clean_checkout(&git, &plan.workspace_root, "Project root checkout").await?;
        }

        let source_ref = format!("refs/heads/{}", plan.source_branch);
        let target_ref = format!("refs/heads/{target_branch}");
        let source_oid = git
            .stdout(
                "thread.promote",
                &plan.workspace_root,
                &[
                    "rev-parse",
                    "--verify",
                    "--end-of-options",
                    &format!("{source_ref}^{{commit}}"),
                ],
            )
            .await
            .map_err(|err| {
                refuse(format!(
                    "Source branch \"{}\" does not exist: {}",
                    plan.source_branch, err.detail
                ))
            })?
            .trim()
            .to_owned();
        let previous_target_oid = git
            .stdout(
                "thread.promote",
                &plan.workspace_root,
                &[
                    "rev-parse",
                    "--verify",
                    "--end-of-options",
                    &format!("{target_ref}^{{commit}}"),
                ],
            )
            .await
            .map_err(|err| {
                refuse(format!(
                    "Target branch \"{target_branch}\" does not exist: {}",
                    err.detail
                ))
            })?
            .trim()
            .to_owned();

        let ahead_count: u64 = git
            .stdout(
                "thread.promote",
                &plan.workspace_root,
                &[
                    "rev-list",
                    "--count",
                    "--end-of-options",
                    &format!("{previous_target_oid}..{source_oid}"),
                ],
            )
            .await
            .map_err(|err| {
                refuse(format!(
                    "Could not inspect commits to promote: {}",
                    err.detail
                ))
            })?
            .trim()
            .parse()
            .unwrap_or(0);
        if ahead_count == 0 {
            return Err(refuse(format!(
                "Source branch \"{}\" has no commits ahead of \"{target_branch}\".",
                plan.source_branch
            )));
        }

        // Refuse if any linked worktree (other than workspace.root itself) has `target_branch`
        // checked out: updating refs/heads/<target_branch> via update-ref would otherwise move
        // that worktree's HEAD underneath its working tree.
        let worktrees =
            crate::worktree::list::list_worktrees(&git, "thread.promote", &plan.workspace_root)
                .await
                .map_err(|err| {
                    refuse(format!(
                        "Could not inspect repository worktrees before promotion: {}",
                        err.detail
                    ))
                })?;
        for wt in &worktrees {
            if wt.branch.as_deref() == Some(target_branch.as_str())
                && !crate::worktree::directory::same_real_path(&wt.path, &plan.workspace_root)
            {
                return Err(refuse(format!(
                    "Target branch \"{target_branch}\" is checked out in another worktree ({}) and cannot be updated in place.",
                    wt.path.display()
                )));
            }
        }

        let commit_msg = req
            .commit_message
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("Promote thread {} ({})", id, plan.source_branch));

        let candidate_oid = match req.mode {
            PromoteMode::FastForward => {
                let ancestor = git
                    .run(
                        "thread.promote",
                        &plan.workspace_root,
                        &[
                            "merge-base",
                            "--is-ancestor",
                            &previous_target_oid,
                            &source_oid,
                        ],
                        GitOptions {
                            allow_non_zero_exit: true,
                            ..Default::default()
                        },
                    )
                    .await
                    .map_err(|err| {
                        refuse(format!(
                            "Fast-forward promote of \"{}\" into \"{target_branch}\" failed: {}",
                            plan.source_branch, err.detail
                        ))
                    })?;
                if !ancestor.success() {
                    return Err(refuse(format!(
                        "Fast-forward promote of \"{}\" into \"{target_branch}\" failed: target branch is not an ancestor of source branch.",
                        plan.source_branch
                    )));
                }
                source_oid.clone()
            }
            PromoteMode::MergeNoFf | PromoteMode::Squash => {
                let scratch_parent = self.inner.opts.data_dir.join("scratch");
                std::fs::create_dir_all(&scratch_parent).map_err(|err| {
                    Refusal::new(
                        Reason::Internal,
                        format!("Could not prepare scratch directory for promotion: {err}"),
                    )
                })?;
                let tmp_wt =
                    scratch_parent.join(format!("promote-{}", uuid::Uuid::new_v4().simple()));
                let tmp_wt_str = tmp_wt.to_string_lossy().into_owned();

                git.run(
                    "thread.promote",
                    &plan.workspace_root,
                    &[
                        "worktree",
                        "add",
                        "--quiet",
                        "--detach",
                        &tmp_wt_str,
                        &previous_target_oid,
                    ],
                    GitOptions::default(),
                )
                .await
                .map_err(|err| {
                    Refusal::new(
                        Reason::Internal,
                        format!(
                            "Could not create temporary promotion worktree: {}",
                            err.detail
                        ),
                    )
                })?;

                let merge_result: Result<String, Refusal> = async {
                    match req.mode {
                        PromoteMode::MergeNoFf => {
                            git.run(
                                "thread.promote",
                                &tmp_wt,
                                &["merge", "--no-ff", "-m", &commit_msg, &source_oid],
                                GitOptions::default(),
                            )
                            .await
                            .map_err(|err| {
                                refuse(format!(
                                    "Merge promote of \"{}\" into \"{target_branch}\" failed: {}",
                                    plan.source_branch, err.detail
                                ))
                            })?;
                        }
                        PromoteMode::Squash => {
                            git.run(
                                "thread.promote",
                                &tmp_wt,
                                &["merge", "--squash", &source_oid],
                                GitOptions::default(),
                            )
                            .await
                            .map_err(|err| {
                                refuse(format!(
                                    "Squash promote of \"{}\" into \"{target_branch}\" failed: {}",
                                    plan.source_branch, err.detail
                                ))
                            })?;
                            git.run(
                                "thread.promote",
                                &tmp_wt,
                                &["commit", "-m", &commit_msg],
                                GitOptions::default(),
                            )
                            .await
                            .map_err(|err| {
                                refuse(format!(
                                    "Squash commit for \"{}\" into \"{target_branch}\" failed: {}",
                                    plan.source_branch, err.detail
                                ))
                            })?;
                        }
                        PromoteMode::FastForward => unreachable!(),
                    }
                    let oid = git
                        .stdout("thread.promote", &tmp_wt, &["rev-parse", "HEAD"])
                        .await
                        .map_err(|err| {
                            Refusal::new(
                                Reason::Internal,
                                format!("Could not read promoted commit OID: {}", err.detail),
                            )
                        })?
                        .trim()
                        .to_owned();
                    Ok(oid)
                }
                .await;

                // Always remove temporary detached worktree on both success and failure.
                let _ = git
                    .run(
                        "thread.promote",
                        &plan.workspace_root,
                        &["worktree", "remove", "--force", &tmp_wt_str],
                        GitOptions {
                            allow_non_zero_exit: true,
                            ..Default::default()
                        },
                    )
                    .await;
                if tmp_wt.exists() {
                    let _ = std::fs::remove_dir_all(&tmp_wt);
                }
                let _ = git
                    .run(
                        "thread.promote",
                        &plan.workspace_root,
                        &["worktree", "prune"],
                        GitOptions {
                            allow_non_zero_exit: true,
                            ..Default::default()
                        },
                    )
                    .await;

                merge_result?
            }
        };

        // Re-verify source thread did not start running before updating the target ref (TOCTOU guard).
        if self.is_thread_running(id) {
            return Err(refuse(format!(
                "Thread {id} started running before promotion completed."
            )));
        }

        if updating_checked_out_root {
            if self.has_active_local_thread_for_root(&plan.workspace_root, id) {
                return Err(refuse(format!(
                    "Another active local thread started in {} before promotion completed.",
                    plan.workspace_root.display()
                )));
            }
            ensure_clean_checkout(&git, &plan.workspace_root, "Project root checkout").await?;
            let current_target_oid = git
                .stdout(
                    "thread.promote",
                    &plan.workspace_root,
                    &[
                        "rev-parse",
                        "--verify",
                        "--end-of-options",
                        &format!("{target_ref}^{{commit}}"),
                    ],
                )
                .await
                .map_err(|err| {
                    refuse(format!(
                        "Could not re-verify target branch \"{target_branch}\": {}",
                        err.detail
                    ))
                })?
                .trim()
                .to_owned();
            if current_target_oid != previous_target_oid {
                return Err(refuse(format!(
                    "Target branch \"{target_branch}\" moved concurrently during promotion."
                )));
            }
            git.run(
                "thread.promote",
                &plan.workspace_root,
                &[
                    "merge",
                    "--ff-only",
                    "--no-overwrite-ignore",
                    "--quiet",
                    &candidate_oid,
                ],
                GitOptions::default(),
            )
            .await
            .map_err(|err| {
                refuse(format!(
                    "Could not fast-forward project root on \"{target_branch}\": {}",
                    err.detail
                ))
            })?;
        } else {
            // Target branch is not checked out in workspace.root: update ref atomically via CAS
            // without touching workspace.root's checked-out branch or working tree.
            git.run(
                "thread.promote",
                &plan.workspace_root,
                &[
                    "update-ref",
                    &target_ref,
                    &candidate_oid,
                    &previous_target_oid,
                ],
                GitOptions::default(),
            )
            .await
            .map_err(|err| {
                refuse(format!(
                    "Atomic ref update for \"{target_branch}\" failed: {}",
                    err.detail
                ))
            })?;
        }

        Ok(PromoteOutcome {
            thread_id: id.clone(),
            source_branch: plan.source_branch,
            target_branch,
            previous_target_oid,
            promoted_oid: candidate_oid,
            mode: req.mode,
        })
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
            Box::pin(self.delete_thread_with_receipt(id))
                .await
                .map(Some)
        } else {
            Box::pin(self.delete_thread_hard(id)).await.map(|()| None)
        }
    }

    /// Hard-deletes a thread immediately without creating a 7-day soft-delete recovery receipt.
    /// Used when soft-delete receipts are disabled and when rolling back a failed internal create.
    pub async fn delete_thread_hard(&self, id: &ThreadId) -> Result<(), Refusal> {
        if self.inner.store.card(id).is_none() {
            return Err(Refusal::new(
                crate::api::Reason::ThreadNotFound,
                "thread not found",
            ));
        }
        let not_found = || Refusal::new(crate::api::Reason::ThreadNotFound, "thread not found");
        let actor = self.actor(id).ok_or_else(not_found)?;
        let (reply, answer) = tokio::sync::oneshot::channel();
        actor.send(Msg::Delete(reply)).map_err(|_| not_found())?;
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
        Box::pin(self.delete_thread_with_receipt_inner(id)).await
    }

    async fn delete_thread_with_receipt_inner(
        &self,
        id: &ThreadId,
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
        actor.send(Msg::Delete(reply)).map_err(|_| not_found())?;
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
        let persist_result = {
            let data_dir = data_dir.clone();
            let snapshot_dir = snapshot_dir.clone();
            let (store, thread_id) = (self.inner.store.clone(), id.clone());
            let card_clone = card.clone();
            let receipt_clone = receipt.clone();
            tokio::task::spawn_blocking(move || -> Result<(), String> {
                let snapshot_write = (|| -> std::io::Result<()> {
                    std::fs::create_dir_all(&snapshot_dir)?;
                    copy_thread_dir_held(&*store, &thread_id, &data_dir, &snapshot_dir)?;
                    let bundle = ThreadRestoreBundle {
                        version: RESTORE_BUNDLE_VERSION,
                        card: card_clone,
                        events,
                        was_bot_chat_tab,
                    };
                    let mut bytes = serde_json::to_vec_pretty(&bundle)
                        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
                    bytes.push(b'\n');
                    std::fs::write(snapshot_dir.join(RESTORE_BUNDLE_FILE), bytes)?;
                    Ok(())
                })();
                if let Err(err) = snapshot_write {
                    let _ = std::fs::remove_dir_all(&snapshot_dir);
                    return Err(format!(
                        "could not create soft-delete recovery snapshot: {err}"
                    ));
                }

                let _guard = RECEIPTS_LOCK.lock().unwrap_or_else(|p| p.into_inner());
                let existing = match read_delete_receipts(&data_dir) {
                    Ok(receipts) => receipts,
                    Err(err) => {
                        let _ = std::fs::remove_dir_all(&snapshot_dir);
                        return Err(format!("could not read soft-delete receipts: {err}"));
                    }
                };
                let mut kept = Vec::with_capacity(existing.len() + 1);
                for mut item in existing {
                    if is_receipt_expired(&item, deleted_ms) {
                        if remove_snapshot_checked(&data_dir, &item.snapshot_dir, &item.receipt_id)
                            .is_err()
                        {
                            kept.push(item);
                        }
                    } else if item.restored_at.is_some() && !item.snapshot_purged {
                        if remove_snapshot_checked(&data_dir, &item.snapshot_dir, &item.receipt_id)
                            .is_ok()
                        {
                            item.snapshot_purged = true;
                        }
                        kept.push(item);
                    } else {
                        kept.push(item);
                    }
                }
                kept.push(receipt_clone);
                if let Err(err) = write_delete_receipts(&data_dir, &kept) {
                    let _ = std::fs::remove_dir_all(&snapshot_dir);
                    return Err(format!("could not persist soft-delete receipt: {err}"));
                }
                Ok(())
            })
            .await
            .map_err(|err| format!("soft-delete persistence task failed: {err}"))
            .and_then(|res| res)
        };
        if let Err(message) = persist_result {
            self.retire_actor(id, &actor);
            return Err(Refusal::new(Reason::Internal, message));
        }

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
                let _guard = RECEIPTS_LOCK.lock().unwrap_or_else(|p| p.into_inner());
                if let Ok(mut receipts) = read_delete_receipts(&data_dir) {
                    receipts.retain(|r| r.receipt_id != receipt_id);
                    if write_delete_receipts(&data_dir, &receipts).is_ok()
                        && let Err(rm_err) =
                            remove_snapshot_checked(&data_dir, &rollback_snapshot, &receipt_id)
                    {
                        tracing::warn!(
                            receipt_id = %receipt_id,
                            reason = %rm_err.message,
                            "could not remove rollback snapshot directory"
                        );
                    }
                }
            })
            .await;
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
        // The host's other state for the thread goes only once its card is gone; after a failed
        // delete the thread is still there, and a fresh actor may already be using it.
        if seq.is_some() || result.is_ok() {
            // Live card is now removed from the store: clear durable delete_in_progress intent.
            receipt.delete_in_progress = false;
            let finalize_data_dir = data_dir.clone();
            let finalize_receipt_id = receipt_id.clone();
            let _ = tokio::task::spawn_blocking(move || {
                let _guard = RECEIPTS_LOCK.lock().unwrap_or_else(|p| p.into_inner());
                if let Ok(mut receipts) = read_delete_receipts(&finalize_data_dir) {
                    let mut updated = false;
                    for item in &mut receipts {
                        if item.receipt_id == finalize_receipt_id && item.delete_in_progress {
                            item.delete_in_progress = false;
                            updated = true;
                        }
                    }
                    if updated {
                        let _ = write_delete_receipts(&finalize_data_dir, &receipts);
                    }
                }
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
                    let _guard = RECEIPTS_LOCK.lock().unwrap_or_else(|p| p.into_inner());
                    match read_delete_receipts(&data_dir) {
                        Ok(mut receipts) => {
                            receipts.retain(|r| r.receipt_id != receipt_id);
                            let _ = write_delete_receipts(&data_dir, &receipts);
                        }
                        Err(read_err) => {
                            tracing::warn!(
                                %read_err,
                                "could not read delete receipts during delete rollback"
                            );
                        }
                    }
                    if let Err(rm_err) =
                        remove_snapshot_checked(&data_dir, &rollback_snapshot, &receipt_id)
                    {
                        tracing::warn!(
                            receipt_id = %receipt_id,
                            reason = %rm_err.message,
                            "could not remove rollback snapshot directory"
                        );
                    }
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
        let now = now_ms();
        prune_expired_delete_receipts(data_dir, now).map_err(|err| {
            Refusal::new(
                Reason::Internal,
                format!("could not prune delete receipts: {err}"),
            )
        })?;
        read_delete_receipts(data_dir)
            .map(|receipts| {
                receipts
                    .into_iter()
                    .filter(|r| !is_receipt_expired(r, now) && !r.delete_in_progress)
                    .collect()
            })
            .map_err(|err| {
                Refusal::new(
                    Reason::Internal,
                    format!("could not read delete receipts: {err}"),
                )
            })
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
        let now = now_ms();
        let receipts = read_delete_receipts(data_dir).map_err(|err| {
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
        if receipts[pos].delete_in_progress
            || receipts[pos].restore_in_progress
            || is_receipt_op_active(receipt_id)
        {
            return Err(refuse(format!(
                "Delete receipt \"{receipt_id}\" has an operation currently in progress."
            )));
        }
        if receipts[pos].restored_at.is_some() {
            return Err(refuse(format!(
                "Delete receipt \"{receipt_id}\" has already been restored."
            )));
        }
        let target_thread_id = receipts[pos].thread_id.clone();

        // Refuse if any sibling receipt for the same thread is currently in an active delete or
        // restore transaction, so purge never races an in-flight operation.
        if receipts.iter().enumerate().any(|(idx, item)| {
            idx != pos
                && item.thread_id == target_thread_id
                && (item.delete_in_progress
                    || item.restore_in_progress
                    || is_receipt_op_active(&item.receipt_id))
        }) {
            return Err(refuse(format!(
                "Another delete or restore is currently in progress for thread {target_thread_id}."
            )));
        }

        // Fail-closed remove snapshots for EVERY sibling receipt belonging to the same thread
        // FIRST (restored, expired, interrupted-delete, or duplicate active), then remove and
        // verify the target snapshot itself, BEFORE updating the ledger. That way permanent
        // deletion never reports success while any copy of the conversation remains on disk,
        // and a failure on an older copy leaves the target receipt intact for retry.
        for (idx, item) in receipts.iter().enumerate() {
            if idx != pos && item.thread_id == target_thread_id {
                remove_snapshot_checked(data_dir, &item.snapshot_dir, &item.receipt_id)?;
            }
        }
        remove_snapshot_checked(data_dir, &receipts[pos].snapshot_dir, receipt_id)?;

        let mut kept = Vec::with_capacity(receipts.len().saturating_sub(1));
        for (idx, mut item) in receipts.into_iter().enumerate() {
            if idx == pos || item.thread_id == target_thread_id {
                // Target and all sibling snapshots for this permanently deleted thread are now
                // confirmed removed above; drop their ledger entries too.
                continue;
            }
            if is_receipt_expired(&item, now) {
                if remove_snapshot_checked(data_dir, &item.snapshot_dir, &item.receipt_id).is_err()
                {
                    kept.push(item);
                }
            } else if item.restored_at.is_some() && !item.snapshot_purged {
                if remove_snapshot_checked(data_dir, &item.snapshot_dir, &item.receipt_id).is_ok() {
                    item.snapshot_purged = true;
                }
                kept.push(item);
            } else {
                kept.push(item);
            }
        }
        write_delete_receipts(data_dir, &kept).map_err(|err| {
            Refusal::new(
                Reason::Internal,
                format!("could not update delete receipts: {err}"),
            )
        })?;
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
            host.restore_deleted_thread_blocking(&receipt_id, bot_id.as_ref(), max_bot_tabs)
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

        // Enforce strict path containment inside <data_dir>/deleted-threads/ before reading any file.
        let snapshot_dir = validate_snapshot_dir(data_dir, &receipt.snapshot_dir).map_err(|err| {
            Refusal::new(
                Reason::NotAllowed,
                format!("Recovery snapshot path for delete receipt \"{receipt_id}\" is invalid: {err}"),
            )
        })?;
        let bundle_path = snapshot_dir.join(RESTORE_BUNDLE_FILE);
        if !snapshot_dir.is_dir() || !bundle_path.is_file() {
            return Err(Refusal::new(
                Reason::Internal,
                format!("Recovery snapshot for delete receipt \"{receipt_id}\" is missing."),
            ));
        }
        let real_bundle = std::fs::canonicalize(&bundle_path).map_err(|err| {
            Refusal::new(
                Reason::Internal,
                format!("Could not resolve recovery snapshot bundle for \"{receipt_id}\": {err}"),
            )
        })?;
        if !real_bundle.starts_with(&snapshot_dir) {
            return Err(Refusal::new(
                Reason::NotAllowed,
                format!(
                    "Recovery snapshot bundle for delete receipt \"{receipt_id}\" escapes its snapshot directory."
                ),
            ));
        }

        let bundle_bytes = std::fs::read(&real_bundle).map_err(|err| {
            Refusal::new(
                Reason::Internal,
                format!("Could not read recovery snapshot for \"{receipt_id}\": {err}"),
            )
        })?;
        let bundle: ThreadRestoreBundle = serde_json::from_slice(&bundle_bytes).map_err(|err| {
            Refusal::new(
                Reason::Internal,
                format!("Recovery snapshot for \"{receipt_id}\" is corrupted: {err}"),
            )
        })?;
        if bundle.version != RESTORE_BUNDLE_VERSION {
            return Err(Refusal::new(
                Reason::Internal,
                format!(
                    "Unsupported recovery snapshot version {} for \"{receipt_id}\".",
                    bundle.version
                ),
            ));
        }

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

fn peek_restore_bundle(data_dir: &Path, receipt_id: &str) -> Option<ThreadRestoreBundle> {
    let _guard = RECEIPTS_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let receipts = read_delete_receipts(data_dir).ok()?;
    let receipt = receipts.iter().find(|r| r.receipt_id == receipt_id)?;
    let snapshot_dir = validate_snapshot_dir(data_dir, &receipt.snapshot_dir).ok()?;
    let bundle_path = snapshot_dir.join(RESTORE_BUNDLE_FILE);
    let real_bundle = std::fs::canonicalize(&bundle_path).ok()?;
    if !real_bundle.starts_with(&snapshot_dir) {
        return None;
    }
    let bytes = std::fs::read(&real_bundle).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Best-effort read of the bot owning a soft-deleted bot chat-tab receipt so
/// [`Host::restore_deleted_thread`] can acquire `lock_bot_lifecycle` before touching the store.
fn peek_restore_bot_id(data_dir: &Path, receipt_id: &str) -> Option<BotId> {
    let bundle = peek_restore_bundle(data_dir, receipt_id)?;
    is_bot_chat_tab_bundle(&bundle)
        .then_some(bundle.card.bot_id)
        .flatten()
}
