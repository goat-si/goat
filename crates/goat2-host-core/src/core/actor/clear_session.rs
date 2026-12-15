//! Actor methods: `/clear`, shared reset preflight/stop, and in-thread rewind/branch switching.

use super::*;
pub(crate) use bp::{RewindBranchOut, RewindBranchReq};
use goat2_contracts::{
    BranchExecutionMode as Mode, BranchSwitchedResult, CheckpointRestoreAnswer, Fold,
};
use goat2_host_ports::checkpoint_restore::{apply_rewind_checkpoint, serve_checkpoint_redo};
use goat2_host_ports::core::branch as bp;

impl Actor {
    pub(super) fn reset_preflight_blocker(&self, fold: &Fold, action: &str) -> Option<Refusal> {
        if !self.fork_holds.is_empty() {
            return Some(Refusal::new(
                Reason::ThreadRunning,
                format!("The thread is being forked; retry {action} once the fork is made."),
            ));
        }
        if !fold.held_inputs.is_empty()
            || fold
                .open_requests
                .iter()
                .any(|r| r.kind == RequestKind::Resend)
        {
            return Some(Refusal::new(
                Reason::InvalidRequest,
                format!("Resend or drop the unconfirmed message before {action}."),
            ));
        }
        if !fold.pending_steers.is_empty() {
            return Some(Refusal::new(
                Reason::ThreadRunning,
                format!("A steer is currently in flight; retry {action} once it settles."),
            ));
        }
        None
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
                self.host.running_items_clear(&self.id);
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

    async fn retire_for_branch(&mut self, card: &ThreadCard, reason: &str) {
        if self.session.is_some() {
            self.stop_session(reason).await;
        }
        self.pgen += 1;
        self.host.revoke_tokens(&self.id);
        self.brief_due = None;
        self.portable_delivered = false;
        if card.kind == ThreadKind::Bot
            && let Some(bot) = crate::bot::registry::bot_of_thread(&self.host, &self.id)
        {
            let _ = crate::bot::brief::forget_record(&self.host, &bot);
        }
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
            self.brief_due = None;
            if card.kind == ThreadKind::Bot
                && let Some(bot) = crate::bot::registry::bot_of_thread(&self.host, &self.id)
            {
                let _ = crate::bot::brief::forget_record(&self.host, &bot);
            }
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

    #[inline(never)]
    pub(super) fn switch_branch(
        &mut self,
        target_run_id: RunId,
    ) -> BoxFuture<'_, Result<BranchSwitchedResult, Refusal>> {
        Box::pin(async move {
            let (card, _) = self.branch_preflight("switching branches")?;
            let tree = self.load_branch_tree().await?;
            let leaf = tree.resolve_leaf(&target_run_id).ok_or_else(|| {
                Refusal::new(
                    Reason::InvalidRequest,
                    "target run not found in this thread",
                )
            })?;
            if tree.active_head.as_ref() == Some(&leaf) {
                return Ok(bp::branch_result(
                    self.id.clone(),
                    card.applied_seq,
                    Some(leaf),
                    Mode::NativeResume,
                    false,
                    None,
                    None,
                ));
            }
            self.retire_for_branch(&card, "branch switched").await;
            let bot_id = resolve_owning_bot(&self.host, &card).map(|b| b.bot_id);
            let data_dir = self.host.options().data_dir.clone();
            let (mode, engine_ref) = bp::plan_branch_switch_execution(
                &tree,
                Some(&leaf),
                &card.engine.provider_instance_id,
                |r| {
                    bot_id.as_ref().is_some_and(|b| {
                        goat2_host_ports::core::bot_reset_fence::invalidates_ref(
                            &data_dir,
                            b.as_str(),
                            r,
                        )
                    })
                },
            );
            let ev = bp::build_switch_event(leaf.clone(), tree.active_head, mode, engine_ref);
            let appended = self.write_durable(vec![ev])?;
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
        let (card, fold) = self
            .host
            .inner
            .store
            .card_and_fold(&self.id)
            .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found"))?;
        if !matches!(self.phase, Phase::Idle) {
            return Err(Refusal::new(
                Reason::ThreadRunning,
                format!("Stop the current turn before {action}."),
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
        req: RewindBranchReq,
    ) -> BoxFuture<'_, Result<RewindBranchOut, Refusal>> {
        Box::pin(async move {
            let (card, _) = self.branch_preflight("rewinding the conversation")?;
            let tree = self.load_branch_tree().await?;
            let parent = tree.parent_of(&req.target_run_id).ok_or_else(|| {
                Refusal::new(
                    Reason::InvalidRequest,
                    "target run not found in this thread",
                )
            })?;
            let (mut checkpoint_restore, mut redo_id) = (None, None);
            if let Some(turn) = req.restore_checkpoint_turn {
                let svc = self.host.inner.forge.checkpoints().clone();
                let ws_host: Arc<dyn crate::api::WsHost> = Arc::new(self.host.clone());
                let (ans, rid) = apply_rewind_checkpoint(
                    ws_host,
                    &svc,
                    &self.id,
                    card.resolved_cwd(),
                    parent.as_ref(),
                    turn,
                    req.expected_plan_hash.as_deref(),
                )
                .await
                .map_err(|(c, m)| {
                    let code = if c == "invalid_request" {
                        Reason::InvalidRequest
                    } else {
                        Reason::NotAvailable
                    };
                    Refusal::new(code, m)
                })?;
                if matches!(ans, CheckpointRestoreAnswer::Refused { .. }) {
                    return Ok(RewindBranchOut {
                        branch_switched: None,
                        checkpoint_restore: Some(ans),
                    });
                }
                (checkpoint_restore, redo_id) = (Some(ans), rid);
            }
            self.retire_for_branch(&card, "branch rewound").await;
            let (mode, engine_ref) = match parent.as_ref() {
                None => (Mode::FreshRoot, None),
                Some(p) => {
                    self.resolve_rewind_execution(&card, &tree, p, &req.client_request_id)
                        .await
                }
            };
            let restored = req.restore_checkpoint_turn;
            let (events, input_id) = bp::build_rewind_events(
                parent.clone(),
                tree.active_head,
                req,
                mode,
                engine_ref,
                || InputId::new(new_id("in")),
            );
            let appended = match self.write_durable(events) {
                Ok(a) => a,
                Err(err) => {
                    if let Some(rid) = redo_id {
                        let _ = serve_checkpoint_redo(
                            Arc::new(self.host.clone()),
                            self.host.inner.forge.checkpoints(),
                            &self.id,
                            &rid,
                        )
                        .await;
                    }
                    return Err(err);
                }
            };
            let seq = appended
                .lines
                .first()
                .map_or(appended.card.applied_seq, |l| l.seq);
            if input_id.is_some() {
                self.maybe_start();
            }
            let switched =
                bp::branch_result(self.id.clone(), seq, parent, mode, true, restored, input_id);
            Ok(RewindBranchOut {
                branch_switched: Some(switched),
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
    ) -> (Mode, Option<goat2_contracts::EngineRef>) {
        let Ok((factory, target_instance, _)) = self
            .host
            .inner
            .providers
            .factory_for_start(card.engine.provider_instance_id.as_str())
        else {
            return (Mode::ContextCarryover, None);
        };
        let caps = factory.capabilities();
        let Some((source, source_turn)) = (caps.threads.can_fork_thread
            && caps.threads.can_fork_from_turn)
            .then(|| tree.native_fork_source(parent, &card.engine.provider_instance_id))
            .flatten()
        else {
            return (Mode::ContextCarryover, None);
        };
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
        match tokio::time::timeout(std::time::Duration::from_secs(20), factory.fork(spec)).await {
            Ok(Ok(r)) if r.driver == source.driver && !r.id.trim().is_empty() => {
                (Mode::NativeFork, Some(r))
            }
            _ => (Mode::ContextCarryover, None),
        }
    }
}
