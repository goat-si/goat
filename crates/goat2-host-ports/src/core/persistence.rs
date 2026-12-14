//! Admission and durable session binding for a single persistence continuation.

use crate::api::{Refusal, commands::Reason};
use goat2_contracts::{
    EngineDriver, EngineRef, InputId, ProviderGoalStatus, RunId, ThreadCard, ThreadCursor,
    ThreadStatus,
};
use goat2_engine_api::{PERSISTENCE_RESUME_INPUT_PREFIX as PREFIX, persistence_resume_id};
use goat2_host_engines::providers::Providers;
use sha2::{Digest, Sha256};

pub const CONTINUE_TEXT: &str = "Continue the paused task.";

pub fn stale() -> Refusal {
    Refusal::new(
        Reason::NotAllowed,
        "The persistent turn or session changed. Refresh the thread.",
    )
}

pub fn supports_resume(providers: &Providers, card: &ThreadCard) -> bool {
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

pub fn goal_busy(card: &ThreadCard) -> bool {
    card.goal.as_ref().is_some_and(|goal| {
        matches!(
            goal.status,
            ProviderGoalStatus::Active | ProviderGoalStatus::Unknown(_)
        )
    })
}

/// A paused turn can only continue on its original native thread. The engine's opaque
/// identifier never appears in an input id. Keep the binding through the queue and replay.
fn session_key(card: &ThreadCard) -> Option<String> {
    let reference = card.engine_ref.as_ref()?;
    if reference.id.trim().is_empty()
        || reference.driver != EngineDriver::Codex
        || card.engine.provider_instance_id != card.engine.model_selection.instance_id
        || card.engine.model_selection.persistence_mode() != Some(true)
        || card.handoff_pending.is_some()
    {
        return None;
    }
    let bytes = serde_json::to_vec(&(
        &card.id,
        &card.epoch,
        reference,
        &card.engine.model_selection,
    ))
    .ok()?;
    Some(format!("{:x}", Sha256::digest(bytes)))
}

pub fn is_resume(id: &InputId) -> bool {
    persistence_resume_id(id).is_some()
}

pub fn session_matches(card: &ThreadCard, id: &InputId, session: Option<&EngineRef>) -> bool {
    !goal_busy(card)
        && card.archived_at.is_none()
        && card.engine_ref.as_ref() == session
        && session_key(card).is_some_and(|key| {
            persistence_resume_id(id)
                .is_some_and(|original| original.starts_with(&format!("{PREFIX}{key}:")))
        })
}

pub struct ResumeGuard {
    pub run: RunId,
    pub input_id: InputId,
}

impl ResumeGuard {
    pub fn new(card: &ThreadCard, run: RunId) -> Option<Self> {
        let key = session_key(card)?;
        Some(Self {
            input_id: InputId::new(format!("{PREFIX}{key}:{run}")),
            run,
        })
    }

    /// Checked again under the store slot lock. Idle excludes queued work and open
    /// requests by the store's status precedence. A past recovery cursor alone is insufficient.
    pub fn admits(&self, card: &ThreadCard, boundary: &ThreadCursor) -> bool {
        card.epoch == boundary.epoch
            && card.applied_seq == boundary.seq
            && card.persistence_paused_run_id.as_ref() == Some(&self.run)
            && card.active_run_id.is_none()
            && card.status == ThreadStatus::Idle
            && card.fenced.is_none()
            && session_matches(card, &self.input_id, card.engine_ref.as_ref())
    }
}
