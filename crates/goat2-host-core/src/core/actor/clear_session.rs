//! Actor methods: `/clear` (Session Context Reset) and Bot Session Reset (`clear_session`).

use super::*;

impl Actor {
    /// Reset the thread or bot conversation's active provider context window without deleting
    /// prior transcript lines. Stops any live run or engine session, clears the bot brief record
    /// (for bot chats), and appends a durable `session.cleared` divider event.
    #[inline(never)]
    pub(super) fn clear_session(
        &mut self,
        reason: goat2_contracts::SessionClearReason,
    ) -> BoxFuture<'_, Result<goat2_contracts::SessionClearedResult, Refusal>> {
        Box::pin(self.clear_session_inner(reason))
    }

    async fn clear_session_inner(
        &mut self,
        reason: goat2_contracts::SessionClearReason,
    ) -> Result<goat2_contracts::SessionClearedResult, Refusal> {
        let store = self.host.inner.store.clone();
        let card = store
            .card(&self.id)
            .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found"))?;
        let fold = store
            .fold(&self.id)
            .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found"))?;

        if !self.fork_holds.is_empty() {
            return Err(Refusal::new(
                Reason::ThreadRunning,
                "The thread is being forked; clear the session once the fork is made.",
            ));
        }
        if !fold.held_inputs.is_empty()
            || fold
                .open_requests
                .iter()
                .any(|r| r.kind == RequestKind::Resend)
        {
            return Err(Refusal::new(
                Reason::InvalidRequest,
                "Resend or drop the unconfirmed message before clearing the session.",
            ));
        }
        if !fold.pending_steers.is_empty() {
            return Err(Refusal::new(
                Reason::ThreadRunning,
                "A steer is currently in flight; clear the session once it settles.",
            ));
        }

        // Cleanly stop any in-flight start or active run before appending `session.cleared`.
        match &mut self.phase {
            Phase::Idle => {
                if self.session.is_some() {
                    self.stop_session("session cleared").await;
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
                self.fail_pending_goal_control(Reason::NotAllowed, "session cleared");
                self.withdraw_starts();
                if self.session.is_some() {
                    self.stop_session("session cleared").await;
                }
            }
            Phase::Running(_) => {
                self.stop_screen().await?;
                let turn_id = {
                    let Phase::Running(run) = &mut self.phase else {
                        unreachable!("matched a running run");
                    };
                    run.stopping = true;
                    if run.interrupted_by.is_none() {
                        run.interrupted_by = Some(Box::new(InterruptedBy {
                            reason: Some("session cleared".to_owned()),
                            stopped_by: Some(goat2_contracts::StoppedBy::Person),
                        }));
                    }
                    run.turn_id.clone()
                };
                self.host.runtime_update(&self.id, |rt| rt.stopping = true);
                self.host.running_items_clear(&self.id);
                if !turn_id.is_empty()
                    && let Some(s) = &self.session
                {
                    let _ = s.session.interrupt(&turn_id).await;
                }
                if self.session.is_some() {
                    self.stop_session("session cleared").await;
                }
                self.finish_run_inner(
                    RunOutcome::Interrupted,
                    Some("session cleared".to_owned()),
                    false,
                )
                .await;
            }
        }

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
            .map(|l| l.seq)
            .unwrap_or(appended.card.applied_seq);

        self.maybe_start();
        self.try_settle_after().await;

        Ok(goat2_contracts::SessionClearedResult {
            thread_id: self.id.clone(),
            seq,
            reason,
        })
    }
}
