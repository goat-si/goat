//! Pause is an intent until the matching engine event arrives. Resume admits a
//! single visible input through the same checked write as other guarded sends.

use super::*;
use goat2_contracts::PersistenceControlAction;
use goat2_host_ports::core::persistence::{CONTINUE_TEXT, ResumeGuard, goal_busy, session_matches};

pub(super) fn stale() -> Refusal {
    Refusal::new(
        Reason::NotAllowed,
        "The persistent turn or session changed. Refresh the thread.",
    )
}

impl Actor {
    pub(super) async fn persistence_control(
        &mut self,
        action: PersistenceControlAction,
        expected: RunId,
    ) -> Result<Option<InputId>, Refusal> {
        if self.is_fenced() {
            return Err(fenced_refusal());
        }
        let card = self.host.inner.store.card(&self.id).ok_or_else(stale)?;
        if card.archived_at.is_some()
            || goal_busy(&card)
            || self.pending_goal_control.is_some()
            || self.deferred_bot_switch.is_some()
            || crate::bot::registry::bot_of_thread(&self.host, &self.id)
                .is_some_and(|b| b.archived_at.is_some())
        {
            return Err(stale());
        }
        match action {
            PersistenceControlAction::Pause => {
                let Phase::Running(run) = &self.phase else {
                    return Err(stale());
                };
                let session = self.session.as_ref().ok_or_else(stale)?;
                if card.engine.model_selection.persistence_mode() != Some(true)
                    || !self.supports_resume(&card)
                    || session.provider_instance_id != card.engine.provider_instance_id.as_str()
                    || self.memory_reset_pending
                    || session.memory_forced_withdrawn
                    || session.engine_ref.id.trim().is_empty()
                    || session.engine_ref.driver != goat2_contracts::EngineDriver::Codex
                    || !session.session.is_resumable()
                    || card.handoff_pending.is_some()
                    || card.engine.provider_instance_id != card.engine.model_selection.instance_id
                    || run.run_id != expected
                    || !run.persistent
                    || run.settings.model_selection != card.engine.model_selection
                    || run.stopping
                    || run.turn_id.is_empty()
                    || card.active_run_id.as_ref() != Some(&expected)
                    || card.engine_ref.as_ref() != Some(&session.engine_ref)
                    || session.session.is_exited()
                {
                    return Err(stale());
                }
                if let Some(refused) = brain_refusal() {
                    return Err(refused);
                }
                session
                    .session
                    .pause_persistence(&run.turn_id)
                    .await
                    .map_err(|_| {
                        Refusal::new(
                            Reason::NotAvailable,
                            "The engine could not pause this turn.",
                        )
                    })?;
                // The engine already received the interrupt. Mark stopping before using
                // the normal cascade so it never sends a second interrupt.
                let Phase::Running(run) = &mut self.phase else {
                    return Err(stale());
                };
                run.pause_requested = true;
                run.stopping = true;
                self.host.set_run_stop(&self.id, &expected, false);
                self.host.running_items_clear(&self.id);
                // Acceptance is irreversible even if the caller disconnects while the
                // engine answers. Finish recording and holding it under the screen fence.
                {
                    let _guard = self.host.fence_lock(&self.id).lock_owned().await;
                    self.host.runtime_update(&self.id, |rt| rt.stopping = true);
                    self.host.inner.screen.supervisor().cancel(self.id.as_str());
                }
                self.interrupt_after_screen(true, None, None, true).await;
                Ok(None)
            }
            PersistenceControlAction::Resume => {
                let guard = ResumeGuard::new(&card, expected).ok_or_else(stale)?;
                let boundary = ThreadCursor {
                    epoch: card.epoch.clone(),
                    seq: card.applied_seq,
                };
                if !self.can_resume(&card, &guard, &boundary)
                    || !self.pending().is_empty()
                    || self.resend_blocked()
                    || self.memory_reset_pending
                    || crate::bot::rotation_due(&self.host, &card, card.engine_ref.as_ref())
                        .is_some()
                {
                    return Err(stale());
                }
                self.check_tui_free().await?;
                let input = NewInput {
                    from: InputSource::User,
                    text: CONTINUE_TEXT.into(),
                    mode: Some(InputMode::Followup),
                    client_request_id: format!("persistence-resume:{}", guard.run),
                    target_boundary: Some(boundary),
                    caller_run: None,
                    created_by: None,
                    sender_thread_id: None,
                    creation_source: None,
                    attachments: Vec::new(),
                    context_records: Vec::new(),
                    kind: None,
                    source: None,
                    request_hash: None,
                    model_override: None,
                };
                let ack = Box::pin(self.accept_with_ceiling_inner(
                    input,
                    Vec::new(),
                    false,
                    None,
                    None,
                    None,
                    None,
                    Some(guard),
                ))
                .await?;
                Ok(Some(ack.input_id))
            }
        }
    }

    pub(super) fn can_resume(
        &self,
        card: &ThreadCard,
        guard: &ResumeGuard,
        boundary: &ThreadCursor,
    ) -> bool {
        matches!(self.phase, Phase::Idle)
            && !self.is_fenced()
            && self.pending_goal_control.is_none()
            && !self.auth_held
            && self.fork_holds.is_empty()
            && guard.admits(card, boundary)
            && self.session.as_ref().is_none_or(|s| {
                !s.memory_forced_withdrawn
                    && !s.session.is_exited()
                    && s.session.is_resumable()
                    && s.provider_instance_id == card.engine.provider_instance_id.as_str()
                    && Some(&s.engine_ref) == card.engine_ref.as_ref()
            })
            && self.supports_resume(card)
    }

    fn supports_resume(&self, card: &ThreadCard) -> bool {
        let providers = &self.host.inner.providers;
        let provider = card.engine.provider_instance_id.as_str();
        !providers.is_auth_transition_active(provider)
            && providers
                .validate_instance_enabled_and_allowed(provider)
                .is_ok()
            && crate::bot::models::validate_persistence(
                providers.current().as_deref(),
                &card.engine.model_selection,
            )
            .is_ok()
    }

    pub(super) fn valid_resume_batch(
        &self,
        card: &ThreadCard,
        batch: &[QueuedInput],
        session: Option<&goat2_contracts::EngineRef>,
    ) -> bool {
        batch.iter().all(|input| {
            !goat2_host_ports::core::persistence::is_resume(&input.input_id)
                || (batch.len() == 1
                    && self.pending_goal_control.is_none()
                    && self.session.as_ref().is_none_or(|s| {
                        s.provider_instance_id == card.engine.provider_instance_id.as_str()
                    })
                    && session_matches(card, &input.input_id, session)
                    && self.supports_resume(card))
        })
    }
}
