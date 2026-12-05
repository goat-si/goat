//! Manual updates to a run-bound usage-limit recovery intent.
use super::*;
use goat2_contracts::{
    IsoDateTime, LimitRecoveryAction, LimitRecoveryUpdated, SettledOverride, ThreadStatus,
};

impl Host {
    pub async fn update_limit_recovery(
        &self,
        thread_id: &ThreadId,
        expected_run_id: RunId,
        reset_at: Option<IsoDateTime>,
        action: LimitRecoveryAction,
        client_request_id: String,
    ) -> Result<(), Refusal> {
        super::super::commands::ask(self, thread_id, |reply| Msg::UpdateLimitRecovery {
            expected_run_id,
            reset_at,
            action,
            request_id: client_request_id,
            reply,
        })
        .await
    }
}

impl Actor {
    pub(super) async fn update_limit_recovery(
        &mut self,
        expected_run_id: RunId,
        reset_at: Option<IsoDateTime>,
        action: LimitRecoveryAction,
        request_id: String,
    ) -> Result<(), Refusal> {
        if self.is_fenced() {
            return Err(fenced_refusal());
        }
        let card = self
            .host
            .inner
            .store
            .card(&self.id)
            .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found"))?;
        let recovery = card
            .limit_recovery
            .clone()
            .ok_or_else(|| Refusal::new(Reason::NotAllowed, "no usage-limit recovery"))?;
        if recovery.run_id != expected_run_id || recovery.reset_at != reset_at {
            return Err(Refusal::new(
                Reason::NotAllowed,
                "stale usage-limit recovery",
            ));
        }
        if card.status != ThreadStatus::Failed
            || card.active_run_id.is_some()
            || card.archived_at.is_some()
            || card.settled_override == Some(SettledOverride::Settled)
            || card.needs_you.is_some()
            || card.goal.is_some()
        {
            return Err(Refusal::new(
                Reason::NotAllowed,
                "thread is not eligible for recovery",
            ));
        }
        if action == LimitRecoveryAction::ResumeNow {
            return self
                .admit_limit_continuation(recovery, false, request_id)
                .await;
        }
        let mut refusal = None;
        let written = self.host.append_decided(&self.id, |card| {
            let Some(mut current) = card.limit_recovery.clone() else {
                refusal = Some(Refusal::new(Reason::NotAllowed, "no usage-limit recovery"));
                return Vec::new();
            };
            if current != recovery
                || card.status != ThreadStatus::Failed
                || card.active_run_id.is_some()
                || card.archived_at.is_some()
                || card.settled_override == Some(SettledOverride::Settled)
                || card.needs_you.is_some()
                || card.goal.is_some()
            {
                refusal = Some(Refusal::new(
                    Reason::NotAllowed,
                    "stale or ineligible recovery",
                ));
                return Vec::new();
            }
            let reset = current
                .reset_at
                .as_ref()
                .and_then(|v| crate::thread_actions::rules::parse_ms(&v.0));
            if matches!(
                action,
                LimitRecoveryAction::ResumeAtReset | LimitRecoveryAction::SnoozeUntilReset
            ) && !reset.is_some_and(|at| at > crate::thread_actions::rules::now_ms())
            {
                refusal = Some(Refusal::new(
                    Reason::NotAllowed,
                    "recovery reset is not in the future",
                ));
                return Vec::new();
            }
            let previous_request_id = current.request_id.clone();
            let mut change = None;
            match action {
                LimitRecoveryAction::ResumeAtReset => current.auto_resume = true,
                LimitRecoveryAction::CancelAutoResume => current.auto_resume = false,
                LimitRecoveryAction::SnoozeUntilReset => {
                    current.snooze = true;
                    change = Some(Some(
                        current
                            .reset_at
                            .as_ref()
                            .expect("validated reset")
                            .0
                            .clone(),
                    ));
                }
                LimitRecoveryAction::WakeNow => {
                    if current.snooze
                        && card
                            .snoozed_until
                            .as_deref()
                            .and_then(crate::thread_actions::rules::parse_ms)
                            == reset
                        && reset.is_some()
                    {
                        change = Some(None);
                    }
                    current.snooze = false;
                }
                LimitRecoveryAction::ResumeNow => unreachable!(),
            }
            current.request_id = request_id.clone();
            let mut events = vec![LogEvent::LimitRecoveryUpdated(LimitRecoveryUpdated {
                run_id: current.run_id.clone(),
                generation: current.generation,
                previous_request_id: Some(previous_request_id),
                request_id: request_id.clone(),
                recovery: Some(current),
            })];
            if let Some(snoozed_until) = change {
                events.push(LogEvent::ThreadChanged(Box::new(
                    goat2_contracts::ThreadChanged {
                        snoozed_until: Some(snoozed_until),
                        ..Default::default()
                    },
                )));
            }
            events
        });
        if let Some(err) = refusal {
            return Err(err);
        }
        match written {
            Ok(Some(_)) => Ok(()),
            Ok(None) => Err(Refusal::new(Reason::ThreadNotFound, "thread not found")),
            Err(err) => Err(self.write_failed(&err, OnRefused::Refuse)),
        }
    }
}
