//! Actor methods: the move of a thread to another account of its provider, where it goes on (goat-si/goat#7245).
//! goat2-host-control-runtime decides when; the switch, what continues and who hears about the stopped turn are
//! decided here in one step, so no turn starts on the old account in between.

use goat2_contracts::account_move::{REASON, continue_input_id};
use goat2_host_engines::providers::account_moves::waits_at_limit;
use goat2_host_ports::core::account_move::{continue_text, moved_work_first, open_objective};

use super::*;

/// A run end nobody was told about yet, because the thread was to go on.
pub(super) struct UntoldEnd {
    run_id: RunId,
    status: ChildResultStatus,
    reason: Option<String>,
}

impl Actor {
    #[inline(never)]
    pub(super) fn move_account(
        &mut self,
        selection: goat2_contracts::ModelSelection,
    ) -> BoxFuture<'_, Result<(), Refusal>> {
        Box::pin(self.move_account_inner(selection))
    }

    async fn move_account_inner(
        &mut self,
        selection: goat2_contracts::ModelSelection,
    ) -> Result<(), Refusal> {
        let store = self.host.inner.store.clone();
        let (Some(card), Some(fold)) = (store.card(&self.id), store.fold(&self.id)) else {
            return Err(Refusal::new(Reason::ThreadNotFound, "thread not found"));
        };
        if self.is_fenced() {
            return Err(fenced_refusal());
        }
        if let Some(refused) = self.reset_preflight_blocker(&fold, "moving to another account") {
            return Err(refused);
        }
        let stays = |why: &str| Err(Refusal::passing(Reason::NotAllowed, why));
        if card.archived_at.is_some() {
            return stays("The thread is archived.");
        }
        // Once the turn is stopped nothing may refuse the switch, so what could is checked before.
        let asks = |r: &RequestOpened| r.kind != RequestKind::UsageLimit;
        if fold.open_requests.iter().any(asks) || !fold.steered_inputs.is_empty() {
            return stays("The thread waits for an answer or has an unread message.");
        }
        let goal = open_objective(card.goal.as_ref());
        let text = continue_text(goal);
        match &self.phase {
            Phase::Running(run) if run.stopping || !run.steered.is_empty() => {
                return stays("The turn is stopping or has an unread message.");
            }
            Phase::Running(run) => {
                let run_id = run.run_id.clone();
                self.move_running(run_id, selection, text).await?;
            }
            Phase::Idle if fold.open_requests.is_empty() || self.held => {
                return stays("The thread has no work to go on with.");
            }
            Phase::Idle => self.move_limited(selection, text, goal.is_some()).await?,
            // Its messages are still queued and start on the new account.
            Phase::WaitingPermit | Phase::Starting(_) => {
                let only = self.start_only.clone();
                self.stop_for_reset(REASON, false).await?;
                self.start_only = only;
                self.write_switch(selection, None, None).await?;
            }
        }
        // The work that goes on runs before the messages that waited behind it.
        if let Some(input_ids) = moved_work_first(&self.pending()) {
            let expected_queue_revision = None;
            let edit = QueueEdit::Reorder {
                input_ids,
                expected_queue_revision,
            };
            self.edit_queue(edit).await?;
        }
        self.failover_ended();
        Ok(())
    }

    /// The thread moved or stays: its queue, which waited for that, goes on.
    pub(super) fn failover_ended(&mut self) {
        self.host.inner.providers.end_failover(&self.id);
        self.maybe_start();
    }

    /// The turn stops and its work continues first in the queue. The message is stored before the turn stops.
    async fn move_running(
        &mut self,
        run_id: RunId,
        selection: goat2_contracts::ModelSelection,
        text: String,
    ) -> Result<(), Refusal> {
        let next = self.continue_with(&run_id, text).await?;
        if let Phase::Running(run) = &mut self.phase {
            run.no_cascade = true;
            run.interrupted_by = Some(Box::new(InterruptedBy {
                reason: Some(REASON.to_owned()),
                stopped_by: Some(goat2_contracts::StoppedBy::Host),
            }));
        }
        self.stop_for_reset(REASON, false).await?;
        if let Err(why) = self.write_switch(selection, None, None).await {
            tracing::warn!(thread = %self.id, why = %why.message, "the thread goes on with its old account");
            // It moves once its log is written again.
            if self.is_fenced() {
                return Err(why);
            }
        }
        if self.held {
            // A person holds the queue behind the turn that ran, so only its work goes on.
            self.start_only = Some(next);
        }
        Ok(())
    }

    /// The thread stopped at a limit: its messages are sent again on the new account. The limit request stays open
    /// until they are, so a host that stops in between finds the thread again.
    async fn move_limited(
        &mut self,
        selection: goat2_contracts::ModelSelection,
        text: String,
        has_goal: bool,
    ) -> Result<(), Refusal> {
        let run = self.usage_limited_retryable_run(None)?;
        self.keep_usage_limit = true;
        let switched = self.write_switch(selection, None, None).await;
        self.keep_usage_limit = false;
        switched?;
        let Some(run) = run else {
            self.on_usage_limit_cleared(REASON);
            return Ok(());
        };
        // The switch ended the goal, so the agent is told it instead of the last message.
        if !has_goal {
            let snooze = self.usage_limit_snooze.clone().map(|(until, _)| until);
            let why = "moved to another account".to_owned();
            if (self.retry_usage_limited_run(run.clone(), why, snooze, true)).await? {
                return Ok(());
            }
        }
        self.continue_with(&run, text).await?;
        self.on_usage_limit_cleared(REASON);
        self.maybe_start();
        Ok(())
    }

    async fn continue_with(&mut self, run: &RunId, text: String) -> Result<InputId, Refusal> {
        let id = continue_input_id(run);
        let input = NewInput {
            mode: Some(InputMode::Followup),
            ..NewInput::system(text, id.to_string())
        };
        (self.accept_with_retry(input, id, true).await).map(|ack| ack.input_id)
    }

    /// Whether the thread goes on after this run end: a move ended it, or it reached a limit and another account is
    /// ready. Its parent, launcher and wait-mode children then hear nothing yet.
    pub(super) fn goes_on(&self, limited: bool, reason: Option<&str>) -> bool {
        let next = || {
            let (card, fold) = self.host.inner.store.card_and_fold(&self.id)?;
            let limit = |r: &RequestOpened| r.kind == RequestKind::UsageLimit;
            // Without its request the runner has nothing to move: a person dismissed it.
            (fold.open_requests.iter().any(limit)
                && self.host.inner.providers.expect_failover(&card))
            .then_some(())
        };
        // A result the agent already reported stands, whatever comes after it.
        let reported = self
            .host
            .runtime_of(&self.id)
            .is_some_and(|rt| rt.report.is_some());
        !reported && (reason == Some(REASON) || (limited && !self.held && next().is_some()))
    }

    /// The runner reads the stored card. When that asks a person something else first, nobody takes the thread over.
    pub(super) fn taken_over(&self) -> bool {
        let providers = &self.host.inner.providers;
        let seen = (self.host.inner.store.card(&self.id)).is_some_and(|card| waits_at_limit(&card));
        if providers.is_failing_over(&self.id) && !seen {
            providers.end_failover(&self.id);
            return false;
        }
        true
    }

    /// Tells whoever waits for a run that it ended, or keeps that while the thread goes on.
    pub(super) async fn tell_end(
        &mut self,
        goes_on: bool,
        run_id: RunId,
        status: ChildResultStatus,
        reason: Option<String>,
    ) {
        if !goes_on {
            self.after_run(Some(run_id), status, reason.as_deref())
                .await;
            return;
        }
        self.untold_end = Some(UntoldEnd {
            run_id,
            status,
            reason,
        });
    }

    /// Runs after every message of the actor. The thread does not go on after all (its next message was cancelled, it
    /// was stopped, signed out or deleted, or no account took over), so its last run end is told now.
    pub(super) async fn tell_untold(&mut self) {
        if self.is_fenced() || self.deleted {
            self.host.inner.providers.end_failover(&self.id);
        }
        if self.untold_end.is_none() || matches!(self.phase, Phase::Running(_)) {
            return;
        }
        let blocked = self.auth_held || (self.held && self.start_only.is_none());
        let goes_on = (!blocked && !self.pending().is_empty())
            || self.host.inner.providers.is_failing_over(&self.id);
        if (self.deleted || !goes_on)
            && let Some(end) = self.untold_end.take()
        {
            self.after_run(Some(end.run_id), end.status, end.reason.as_deref())
                .await;
        }
    }
}
