//! Admission of a single durable usage-limit continuation.
use super::*;
use goat2_contracts::{LimitRecovery, LimitRecoveryUpdated, SettledOverride, ThreadStatus};

pub(super) struct RecoveryGuard {
    recovery: LimitRecovery,
    due_only: bool,
    request_id: String,
}

impl RecoveryGuard {
    pub(super) fn eligible(&self, card: &ThreadCard) -> bool {
        let now = crate::thread_actions::rules::now_ms();
        if card.limit_recovery.as_ref() != Some(&self.recovery)
            || card.archived_at.is_some()
            || card.settled_override == Some(SettledOverride::Settled)
            || card.status != ThreadStatus::Failed
            || card.active_run_id.is_some()
            || card.needs_you.is_some()
            || card.handoff_pending.is_some()
            || card.goal.as_ref().is_some_and(|goal| {
                matches!(
                    goal.status,
                    goat2_contracts::ProviderGoalStatus::Active
                        | goat2_contracts::ProviderGoalStatus::UsageLimited
                )
            })
        {
            return false;
        }
        if self.due_only {
            let Some(reset) = self
                .recovery
                .reset_at
                .as_ref()
                .and_then(|v| crate::thread_actions::rules::parse_ms(&v.0))
            else {
                return false;
            };
            let Some(finished) = card
                .latest_run_completed_at
                .as_deref()
                .and_then(crate::thread_actions::rules::parse_ms)
            else {
                return false;
            };
            if !self.recovery.auto_resume
                || reset <= finished
                || reset > now
                || card.snoozed_until.as_deref().is_some_and(|v| {
                    crate::thread_actions::rules::parse_ms(v).is_none_or(|until| until > now)
                })
            {
                return false;
            }
        }
        true
    }

    pub(super) fn consumption(&self) -> LimitRecoveryUpdated {
        LimitRecoveryUpdated {
            snooze_change: None,
            run_id: self.recovery.run_id.clone(),
            generation: self.recovery.generation,
            previous_request_id: Some(self.recovery.request_id.clone()),
            request_id: self.request_id.clone(),
            recovery: None,
        }
    }
}

impl Host {
    pub(in crate::core) async fn deliver_due_limit_recovery(
        &self,
        thread_id: &ThreadId,
        recovery: LimitRecovery,
    ) -> Result<(), Refusal> {
        // Length delimiters keep distinct run/reset/arm tuples distinct even with arbitrary IDs.
        let reset = recovery.reset_at.as_ref().map_or("", |v| v.0.as_str());
        let request_id = format!(
            "limit-recovery:{}:{}:{}:{}:{}:{}",
            recovery.run_id.as_str().len(),
            recovery.run_id,
            reset.len(),
            reset,
            recovery.request_id.len(),
            recovery.request_id
        );
        super::super::commands::ask(self, thread_id, |reply| {
            Msg::LimitContinuation(recovery, true, request_id, reply)
        })
        .await
    }
}

impl Actor {
    pub(super) async fn admit_limit_continuation(
        &mut self,
        recovery: LimitRecovery,
        due_only: bool,
        request_id: String,
    ) -> Result<(), Refusal> {
        if !matches!(self.phase, Phase::Idle)
            || self.held
            || !self.fork_holds.is_empty()
            || self.pending_starts != 0
            || self.preparing
            || self.preparation_failed()
            || self.resend_blocked()
            || !self.pending().is_empty()
        {
            return Err(Refusal::passing(
                Reason::NotAllowed,
                "thread is not idle for usage-limit recovery",
            ));
        }
        self.check_tui_free().await?;
        let input_id = format!(
            "limit-recovery-input:{}:{}:{}:{}",
            recovery.run_id.as_str().len(),
            recovery.run_id,
            request_id.len(),
            request_id
        );
        let guard = RecoveryGuard {
            recovery,
            due_only,
            request_id: format!("limit-recovery-clear:{}:{}", input_id.len(), input_id),
        };
        let card = self
            .host
            .inner
            .store
            .card(&self.id)
            .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found"))?;
        if !guard.eligible(&card) {
            return Err(Refusal::passing(
                Reason::NotAllowed,
                "usage-limit recovery is no longer eligible",
            ));
        }
        self.accept_with_ceiling(
            NewInput {
                model_override: None,
                caller_run: None,
                from: InputSource::System,
                created_by: Some(goat2_contracts::Actor::System),
                sender_thread_id: None,
                creation_source: Some(CreationSource::Server),
                text: "Continue where you left off.".into(),
                attachments: Vec::new(),
                context_records: Vec::new(),
                mode: Some(InputMode::Followup),
                client_request_id: input_id,
                kind: None,
                source: None,
                request_hash: None,
                target_boundary: None,
            },
            Vec::new(),
            true,
            None,
            Some(guard),
        )
        .await
        .map(|_| ())
    }
}
