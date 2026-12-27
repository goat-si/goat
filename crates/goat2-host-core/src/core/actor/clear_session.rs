//! Actor methods: `/clear`, shared reset preflight/stop, and in-thread rewind/branch switching.

use super::*;
pub(crate) use bp::{RewindBranchOut, RewindBranchReq};
use goat2_contracts::{
    BranchExecutionMode as Mode, BranchSwitchedResult, CheckpointRestoreAnswer, Fold,
};
use goat2_host_ports::checkpoint_restore::{
    apply_rewind_checkpoint, compensate_rewind_write_failure, preflight_rewind_checkpoint,
};
use goat2_host_ports::core::branch as bp;

fn access_ended() -> Refusal {
    Refusal::passing(
        Reason::NotAllowed,
        "Access to this thread ended before the change was made.",
    )
}

impl Actor {
    pub(super) fn reset_preflight_blocker(&self, fold: &Fold, action: &str) -> Option<Refusal> {
        let msg = if !self.fork_holds.is_empty() {
            (
                Reason::ThreadRunning,
                format!("The thread is being forked; retry {action} once the fork is made."),
            )
        } else if !fold.held_inputs.is_empty()
            || fold
                .open_requests
                .iter()
                .any(|r| r.kind == RequestKind::Resend)
        {
            (
                Reason::InvalidRequest,
                format!("Resend or drop the unconfirmed message before {action}."),
            )
        } else if !fold.pending_steers.is_empty() {
            (
                Reason::ThreadRunning,
                format!("A steer is currently in flight; retry {action} once it settles."),
            )
        } else {
            return None;
        };
        Some(Refusal::passing(msg.0, msg.1))
    }

    pub(super) async fn stop_for_reset(
        &mut self,
        reason: &str,
        stop_idle: bool,
    ) -> Result<(), Refusal> {
        match &mut self.phase {
            Phase::Idle => {
                if stop_idle && self.session.is_some() {
                    self.stop_session(reason).await;
                }
            }
            Phase::WaitingPermit | Phase::Starting(_) => {
                self.start_only = None;
                if let Some(wait) = self.permit_wait.take() {
                    wait.abort();
                }
                if let Some(wait) = self.plan_probe_wait.take() {
                    wait.abort();
                }
                self.host.inner.sched.withdraw(&self.id);
                if matches!(self.phase, Phase::Starting(_)) {
                    self.pgen += 1;
                    self.host.revoke_tokens(&self.id);
                }
                self.host.clear_start_hold_pending(&self.id, None);
                self.phase = Phase::Idle;
                self.workspace_hold = None;
                self.fail_pending_goal_control(Reason::NotAllowed, reason);
                self.withdraw_starts();
                if stop_idle && self.session.is_some() {
                    self.stop_session(reason).await;
                }
            }
            Phase::Running(_) => {
                self.stop_screen().await?;
                let Phase::Running(run) = &mut self.phase else {
                    unreachable!("matched running");
                };
                run.stopping = true;
                run.interrupted_by.get_or_insert_with(|| {
                    Box::new(InterruptedBy {
                        reason: Some(reason.to_owned()),
                        stopped_by: Some(goat2_contracts::StoppedBy::Person),
                    })
                });
                let turn_id = run.turn_id.clone();
                self.host.runtime_update(&self.id, |rt| rt.stopping = true);
                self.host
                    .running_items_end(&self.id, &self.outlived_items());
                if !turn_id.is_empty()
                    && let Some(s) = &self.session
                {
                    let _ = s.session.interrupt(&turn_id).await;
                }
                if self.session.is_some() {
                    self.stop_session(reason).await;
                }
                self.finish_run_inner(RunOutcome::Interrupted, Some(reason.to_owned()), false)
                    .await;
            }
        }
        Ok(())
    }

    fn clear_bot_brief(&mut self, card: &ThreadCard) {
        self.brief_due = None;
        if card.kind == ThreadKind::Bot
            && let Some(bot) = crate::bot::registry::bot_of_thread(&self.host, &self.id)
        {
            let _ = crate::bot::brief::forget_record(&self.host, &bot);
        }
    }

    async fn retire_for_branch(&mut self, card: &ThreadCard, reason: &str) {
        if self.session.is_some() {
            self.stop_session(reason).await;
        }
        self.pgen += 1;
        self.host.revoke_tokens(&self.id);
        self.portable_delivered = false;
        self.clear_bot_brief(card);
    }

    async fn load_branch_tree(
        &self,
    ) -> Result<goat2_host_ports::core::branch::BranchTree, Refusal> {
        let (store, id) = (self.host.inner.store.clone(), self.id.clone());
        let lines = tokio::task::spawn_blocking(move || {
            goat2_host_ports::core::fork::source::read_source_lines(store.as_ref(), &id)
        })
        .await
        .map_err(|e| Refusal::new(Reason::Internal, format!("branch read failed: {e}")))?
        .map_err(|e| Refusal::new(Reason::Internal, e.message))?;
        Ok(goat2_host_ports::core::branch::BranchTree::from_lines(
            &lines, None,
        ))
    }

    #[inline(never)]
    pub(super) fn clear_session(
        &mut self,
        reason: goat2_contracts::SessionClearReason,
    ) -> BoxFuture<'_, Result<goat2_contracts::SessionClearedResult, Refusal>> {
        Box::pin(async move {
            let (card, fold) = self
                .host
                .inner
                .store
                .card_and_fold(&self.id)
                .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found"))?;
            if let Some(err) = self.reset_preflight_blocker(&fold, "clearing the session") {
                return Err(err);
            }
            self.stop_for_reset("session cleared", true).await?;
            self.clear_bot_brief(&card);
            let appended = self.write_durable(vec![LogEvent::SessionCleared(
                goat2_contracts::SessionCleared {
                    reason,
                    cleared_by: Some(goat2_contracts::Actor::User),
                },
            )])?;
            let seq = appended
                .lines
                .last()
                .map_or(appended.card.applied_seq, |l| l.seq);
            self.maybe_start();
            self.try_settle_after().await;
            Ok(goat2_contracts::SessionClearedResult {
                thread_id: self.id.clone(),
                seq,
                reason,
            })
        })
    }

    /// [Msg::FreshSessionInput] (B-14): the same firing again answers its first input; a busy,
    /// held or queued thread refuses it; else the session stops and the input is admitted with a
    /// system `session.cleared` in the same append.
    #[inline(never)]
    pub(super) fn fresh_session_input(
        &mut self,
        input: NewInput,
    ) -> BoxFuture<'_, Result<InputAck, Refusal>> {
        Box::pin(async move {
            if let Some(ack) = self.prior_wake(&input.client_request_id).await? {
                return Ok(ack);
            }
            let (card, fold) = (self.host.inner.store)
                .card_and_fold(&self.id)
                .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found"))?;
            if !matches!(self.phase, Phase::Idle)
                || self.held
                || card.active_run_id.is_some()
                || !fold.queued_inputs.is_empty()
            {
                return Err(Refusal::new(
                    Reason::ThreadRunning,
                    "The scheduled task's thread is busy; a fresh-session run starts once it is idle",
                ));
            }
            if let Some(err) = self.reset_preflight_blocker(&fold, "starting a fresh session") {
                return Err(err);
            }
            self.check_tui_free().await?;
            self.stop_for_reset("fresh session", true).await?;
            self.clear_bot_brief(&card);
            let cleared = LogEvent::SessionCleared(goat2_contracts::SessionCleared {
                reason: goat2_contracts::SessionClearReason::UserClear,
                cleared_by: Some(goat2_contracts::Actor::System),
            });
            self.accept_with(input, vec![cleared], false).await
        })
    }

    fn bot_ref_invalidated(&self, card: &ThreadCard, ref_id: &str) -> bool {
        let dir = &self.host.options().data_dir;
        resolve_owning_bot(&self.host, card).is_some_and(|b| {
            goat2_host_ports::core::bot_reset_fence::invalidates_ref(dir, b.bot_id.as_str(), ref_id)
        })
    }

    #[inline(never)]
    pub(super) fn switch_branch(
        &mut self,
        target_run_id: RunId,
        authority: Option<goat2_host_mesh::caller_authority::CallerAuthority>,
    ) -> BoxFuture<'_, Result<BranchSwitchedResult, Refusal>> {
        Box::pin(async move {
            let allowed = || authority.as_ref().is_none_or(|a| a.is_allowed());
            let (card, fold) = self.branch_preflight("switching branches")?;
            let tree = self.load_branch_tree().await?;
            let leaf = tree.resolve_leaf(&target_run_id).ok_or_else(|| {
                Refusal::new(
                    Reason::InvalidRequest,
                    "target run not found in this thread",
                )
            })?;
            if tree.active_head.as_ref() == Some(&leaf) {
                let pending = fold
                    .branch_state
                    .as_ref()
                    .and_then(|b| b.pending_carryover.as_ref())
                    .is_some();
                let mode = if pending {
                    Mode::ContextCarryover
                } else {
                    Mode::NativeResume
                };
                return Ok(bp::branch_result(
                    self.id.clone(),
                    card.applied_seq,
                    Some(leaf),
                    mode,
                    false,
                    None,
                    None,
                ));
            }
            let live_resumable = self.session.as_ref().map(|s| s.session.is_resumable());
            let can_resume = self
                .host
                .inner
                .providers
                .factory_for_start(card.engine.provider_instance_id.as_str())
                .is_ok_and(|(f, _, _)| {
                    bp::provider_supports_native_resume(&f.capabilities(), live_resumable)
                });
            if !allowed() {
                return Err(access_ended());
            }
            self.retire_for_branch(&card, "branch switched").await;
            let (mode, engine_ref) = bp::plan_branch_switch_execution(
                &tree,
                Some(&leaf),
                &card.engine.provider_instance_id,
                can_resume,
                |r| self.bot_ref_invalidated(&card, r),
            );
            if !allowed() {
                return Err(access_ended());
            }
            let appended = self.write_durable(vec![bp::build_switch_event(
                leaf.clone(),
                tree.active_head,
                mode,
                engine_ref,
            )])?;
            let seq = appended
                .lines
                .last()
                .map_or(appended.card.applied_seq, |l| l.seq);
            Ok(bp::branch_result(
                self.id.clone(),
                seq,
                Some(leaf),
                mode,
                true,
                None,
                None,
            ))
        })
    }

    fn branch_preflight(&self, action: &str) -> Result<(ThreadCard, Fold), Refusal> {
        if self.is_fenced() {
            return Err(fenced_refusal());
        }
        let (card, fold) = self
            .host
            .inner
            .store
            .card_and_fold(&self.id)
            .ok_or_else(|| Refusal::passing(Reason::ThreadNotFound, "thread not found"))?;
        if !matches!(self.phase, Phase::Idle) {
            return Err(Refusal::passing(
                Reason::ThreadRunning,
                format!("Stop the current turn before {action}."),
            ));
        }
        if !pending_in(&fold).is_empty() {
            return Err(Refusal::passing(
                Reason::InvalidRequest,
                format!("Clear or send queued messages before {action}."),
            ));
        }
        if let Some(err) = self.reset_preflight_blocker(&fold, action) {
            return Err(err);
        }
        Ok((card, fold))
    }

    #[inline(never)]
    pub(super) fn rewind_branch(
        &mut self,
        mut req: RewindBranchReq,
    ) -> BoxFuture<'_, Result<RewindBranchOut, Refusal>> {
        Box::pin(async move {
            let (card, _) = self.branch_preflight("rewinding the conversation")?;
            let tree = self.load_branch_tree().await?;
            let parent = tree.parent_of(&req.target_run_id).ok_or_else(|| {
                Refusal::passing(
                    Reason::InvalidRequest,
                    "target run not found in this thread",
                )
            })?;
            // A command takes no quote (accept refuses to show one the engine does not get).
            if req
                .new_text
                .as_deref()
                .is_some_and(|text| !goat2_contracts::is_slash_command(text))
            {
                let (store, id) = (self.host.inner.store.clone(), self.id.clone());
                let (run, edited) = (req.target_run_id.clone(), req.edited_input_id.clone());
                req.quoted_message = tokio::task::spawn_blocking(move || {
                    goat2_host_ports::core::quoted_message::quote_of_edited(
                        store.as_ref(),
                        &id,
                        &run,
                        edited.as_ref(),
                    )
                })
                .await
                .map_err(|e| Refusal::passing(Reason::Internal, e.to_string()))?
                .map_err(|msg| Refusal::passing(Reason::InvalidRequest, msg))?;
            }
            bp::validate_rewind_request_input_size(&req)
                .map_err(|msg| Refusal::passing(Reason::PayloadTooLarge, msg))?;
            let checkpoint_refusal = |(code, message): (&'static str, String)| {
                let reason = match code {
                    "invalid_request" => Reason::InvalidRequest,
                    "not_allowed" => Reason::NotAllowed,
                    _ => Reason::NotAvailable,
                };
                Refusal::passing(reason, message)
            };
            // Checked before the session ends: a stale or blocked plan changes nothing.
            if let Some(turn) = req.restore_checkpoint_turn {
                let refused = preflight_rewind_checkpoint(
                    Arc::new(self.host.clone()),
                    self.host.inner.forge.checkpoints(),
                    &self.id,
                    card.resolved_cwd(),
                    parent.as_ref(),
                    turn,
                    req.expected_plan_hash.as_deref(),
                )
                .await
                .map_err(checkpoint_refusal)?;
                if refused.is_some() {
                    return Ok(RewindBranchOut {
                        branch_switched: None,
                        checkpoint_restore: refused,
                    });
                }
            }
            if !req.still_allowed() {
                return Err(access_ended());
            }
            self.retire_for_branch(&card, "branch rewound").await;
            let (mode, engine_ref) = match parent.as_ref() {
                None => (Mode::FreshRoot, None),
                Some(p) => {
                    self.resolve_rewind_execution(&card, &tree, p, &req.client_request_id)
                        .await?
                }
            };
            let (mut checkpoint_restore, mut redo_id) = (None, None);
            if let Some(turn) = req.restore_checkpoint_turn {
                let svc = self.host.inner.forge.checkpoints().clone();
                let host = Arc::new(self.host.clone());
                let apply = apply_rewind_checkpoint(
                    host,
                    &svc,
                    &self.id,
                    card.resolved_cwd(),
                    parent.as_ref(),
                    turn,
                    req.expected_plan_hash.as_deref(),
                );
                let applied = match req.authority.clone() {
                    Some(caller) => Box::pin(caller.scope(apply)).await,
                    None => apply.await,
                };
                let (ans, rid) = applied.map_err(checkpoint_refusal)?;
                if matches!(ans, CheckpointRestoreAnswer::Refused { .. }) {
                    return Ok(RewindBranchOut {
                        branch_switched: None,
                        checkpoint_restore: Some(ans),
                    });
                }
                (checkpoint_restore, redo_id) = (Some(ans), rid);
            }
            let restored = req.restore_checkpoint_turn;
            let caller = req.authority.clone();
            let (events, input_id) = bp::build_rewind_events(
                parent.clone(),
                tree.active_head,
                req,
                mode,
                engine_ref,
                || InputId::new(new_id("in")),
            );
            // Read last, with nothing awaited before the write. A restore that already ran is undone below,
            // without asking for the ended access.
            let allowed = caller.is_none_or(|c| c.is_allowed());
            let append_res = if self.is_fenced() || !allowed {
                Err(crate::store::StoreError::InvalidEvent(
                    if allowed {
                        "thread became fenced before branch write"
                    } else {
                        "access to this thread ended before branch write"
                    }
                    .into(),
                ))
            } else {
                self.host.append_durable(&self.id, events)
            };
            let appended = match append_res {
                Ok(a) => a,
                Err(store_err) => {
                    if let Some(rid) = redo_id {
                        let (fence, passing, msg) = compensate_rewind_write_failure(
                            Arc::new(self.host.clone()),
                            self.host.inner.forge.checkpoints(),
                            &self.id,
                            &rid,
                            &store_err,
                        )
                        .await;
                        if fence {
                            self.trip_fence();
                        }
                        return Err(if passing && !self.is_fenced() {
                            Refusal::passing(Reason::InvalidRequest, msg)
                        } else {
                            Refusal::new(Reason::UnknownOutcome, msg)
                        });
                    }
                    if self.is_fenced() {
                        return Err(fenced_refusal());
                    }
                    if !allowed {
                        return Err(access_ended());
                    }
                    return Err(self.write_failed(&store_err, OnRefused::Refuse));
                }
            };
            let seq = appended
                .lines
                .first()
                .map_or(appended.card.applied_seq, |l| l.seq);
            if input_id.is_some() {
                self.set_held(false);
                self.maybe_start();
            }
            Ok(RewindBranchOut {
                branch_switched: Some(bp::branch_result(
                    self.id.clone(),
                    seq,
                    parent,
                    mode,
                    true,
                    restored,
                    input_id,
                )),
                checkpoint_restore,
            })
        })
    }

    async fn resolve_rewind_execution(
        &self,
        card: &ThreadCard,
        tree: &bp::BranchTree,
        parent: &RunId,
        request_id: &str,
    ) -> Result<(Mode, Option<goat2_contracts::EngineRef>), Refusal> {
        let Ok((factory, target_instance, _)) = self
            .host
            .inner
            .providers
            .factory_for_start(card.engine.provider_instance_id.as_str())
        else {
            return Ok((Mode::ContextCarryover, None));
        };
        let Some((source, source_turn)) =
            bp::provider_supports_native_turn_fork(&factory.capabilities())
                .then(|| tree.native_fork_source(parent, &card.engine.provider_instance_id))
                .flatten()
        else {
            return Ok((Mode::ContextCarryover, None));
        };
        if self.bot_ref_invalidated(card, &source.id) {
            return Ok((Mode::ContextCarryover, None));
        }
        let mut target_engine = card.engine.clone();
        target_engine.model_selection = target_engine.model_selection.without_persistence();
        let spec = crate::engine::NativeForkSpec {
            request_id: request_id.to_owned(),
            source: source.clone(),
            source_turn: Some(source_turn),
            target_thread_id: self.id.clone(),
            target_engine,
            target_instance,
        };
        let res = tokio::time::timeout(std::time::Duration::from_secs(20), factory.fork(spec))
            .await
            .map_err(|_| ());
        bp::classify_rewind_fork_result(&source.driver, res)
            .map_err(|msg| Refusal::new(Reason::UnknownOutcome, msg))
    }
}
